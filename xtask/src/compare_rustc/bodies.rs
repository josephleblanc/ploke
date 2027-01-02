//! What each path in the code of functions, consts and statics leads to.
//!
//! rustc says it in two of its outputs. `-Zunpretty=hir-tree` has the paths that names decide. `Lamp::new` is not among
//! them, since rustc needs types for it: that is in `-Zunpretty=thir-tree`, which also has the method of each call `x.glow()`.
//! Both are text for people, so only the few lines that are needed are read. Only what stands in a file is compared, also in the
//! brackets of a macro call. For what macros make see [`super::made`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::BufRead;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use itertools::Itertools;
use ploke_core::Answer;
use syn_parser::parse_crate_with_packages;
use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::bodies::{BodyOwnerId, BodyPlace, UseKind};
use syn_parser::parser::code::Front;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::{
    AnyNodeId, AsAnyNodeId, GraphNode, ItemSpan, ModuleNodeId, TypeDefNode,
};
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::parser::types::{GenericParamKind, GenericParamNode, TypeNode};
use syn_parser::resolve::impls::{CodeOwner, Impls, StdRecord, Ty};
use syn_parser::resolve::module_tree::ModuleTree;
use syn_parser::resolve::type_resolution_v2::bodies::{
    BodyCause, BodyTargetId, CodeReport, CodeUse, Lead, LeadTo, resolve_types_and_bodies,
};

use super::links::{definition, end_of};
use super::shape::Shape;
use super::typed::{self, AllSaid};
use super::{failed, impls_of, stored_label};
use crate::error::XtaskError;
use crate::std_record::known_packages;

const SAVED: &str = "tests/rustc_bodies";

/// A file, and where a path starts and ends in it: `12:5-12:9`.
pub type Place = (String, String);

/// The definition of each path, as in [`super::links`]. An item of another package has only the name of that.
pub type Bodies = BTreeMap<Place, String>;

/// Ends the definition of a type. Types in code are not compared, except in `Lamp { .. }`.
const TYPE: &str = " (type)";

/// Ends the definition of an alias in `Alias { .. }`. ploke names the struct behind it.
const ALIAS: &str = " (alias)";

/// `src/lib.rs:12:5: 12:9 (#0)`. `None` if a macro made it, or for a file of another package.
pub fn place_of(span: &str) -> Option<Place> {
    let span = span.trim().trim_end_matches(',').strip_suffix(" (#0)")?;
    let (start, end) = span.rsplit_once(": ")?;
    let (rest, column) = start.rsplit_once(':')?;
    let (file, line) = rest.rsplit_once(':')?;
    let place = format!("{line}:{column}-{end}");
    (!file.starts_with('/') && !file.starts_with('<')).then(|| (file.to_string(), place))
}

/// In front of an item of another member of the workspace, then the name of its crate.
const MEMBER: char = '@';

/// The name of an item in the crate `package`, where it is called `crate::..` or known by its place.
pub fn name_in(package: &str, name: &str) -> String {
    match name.strip_prefix("crate") {
        Some(path) => format!("{MEMBER}{package}{path}"),
        None => format!("{MEMBER}{package} {name}"),
    }
}

/// `members` are the crates whose items keep their path.
fn known_name(target: &str, members: &HashSet<String>) -> String {
    let target = target.split("::{constructor").next().unwrap_or_default();
    let package = target.split("::").next().unwrap_or_default();
    match package {
        "crate" => target.to_string(),
        _ if members.contains(package) => format!("{MEMBER}{target}"),
        _ => package.to_string(),
    }
}

/// Reads the paths that names decide, and where each impl item is, by its path.
pub fn read_hir(
    printed: impl BufRead,
    members: &HashSet<String>,
) -> Result<(Bodies, HashMap<String, String>), XtaskError> {
    let (mut found, mut places) = (Bodies::new(), HashMap::new());
    let mut item = None;
    let mut path = None;
    let mut kind = String::new();
    // Whether the lines of `res: Def(` are being read
    let mut is_def = false;
    for line in printed.lines() {
        let line = line.map_err(|e| failed("rustc", e))?;
        let text = line.trim_start();
        if line.starts_with("DefId(") {
            item = definition(&line).filter(|name| name.contains("{impl"));
        } else if line.len() - text.len() == 16 && text.starts_with("span: ") {
            let end = end_of(text.trim_start_matches("span: ").trim_end_matches(','));
            if let (Some(item), Some(end)) = (item.take(), end) {
                places.insert(item, end);
            }
        } else if text == "Path {" || text.ends_with(": Path {") {
            path = Some(None);
        } else if let Some(None) = &path {
            path = text.strip_prefix("span: ").and_then(place_of).map(Some);
        } else if let Some(Some(place)) = &path {
            if is_def {
                if let Some(target) = definition(text).filter(|_| text.starts_with("DefId(")) {
                    let mut target = known_name(&target, members);
                    if matches!(
                        &kind[..],
                        "Struct," | "Enum," | "Union," | "TyAlias," | "Variant," | "Trait,"
                    ) {
                        target += if kind == "TyAlias," { ALIAS } else { TYPE };
                    }
                    if !((target.ends_with(TYPE) || target.ends_with(ALIAS))
                        && !target.starts_with("crate")
                        && !target.starts_with(MEMBER))
                        && !matches!(&kind[..], "TyParam," | "AssocTy," | "Mod," | "ConstParam,")
                    {
                        found.insert(place.clone(), target);
                    }
                    (path, is_def) = (None, false);
                } else if kind.is_empty() {
                    kind = text.to_string();
                }
            } else if text.starts_with("res: Def(") {
                (kind, is_def) = (String::new(), true);
            } else if text.starts_with("res: SelfCtor") || text.starts_with("res: SelfTyAlias") {
                found.insert(place.clone(), "Self".to_string() + TYPE);
                path = None;
            } else {
                path = None;
            }
        }
    }
    Ok((found, places))
}

/// Adds the functions and constants that types decide.
pub fn read_thir(
    printed: impl BufRead,
    found: Bodies,
    members: &HashSet<String>,
) -> Result<Bodies, XtaskError> {
    read_functions(printed, found, |target| known_name(&target, members))
}

/// The same with the whole path that rustc has for each: `core::option::{impl#0}::unwrap`, `core::clone::Clone::clone`.
pub fn read_whole_paths(printed: impl BufRead) -> Result<Bodies, XtaskError> {
    read_functions(printed, Bodies::new(), |target| target)
}

fn read_functions(
    printed: impl BufRead,
    mut found: Bodies,
    name: impl Fn(String) -> String,
) -> Result<Bodies, XtaskError> {
    let (mut function, mut place) = (None, None);
    let mut is_const = false;
    for line in printed.lines() {
        let line = line.map_err(|e| failed("rustc", e))?;
        let text = line.trim_start();
        let target = if let Some(ty) = text.strip_prefix("ty: ") {
            function = ty.starts_with("FnDef(").then(|| definition(ty)).flatten();
            None
        } else if let Some(span) = text.strip_prefix("span: ") {
            place = place_of(span);
            None
        } else if text.starts_with("ZstLiteral(") {
            function.take()
        } else if is_const {
            definition(text)
        } else {
            None
        };
        is_const = text == "NamedConst {";
        if let (Some(target), Some(place)) = (target, &place) {
            found.entry(place.clone()).or_insert_with(|| name(target));
        }
    }
    Ok(found)
}

/// `places` has where each impl item is, by its path.
pub fn save(
    package: &str,
    found: &Bodies,
    places: &HashMap<String, String>,
) -> Result<(), XtaskError> {
    let mut text = String::from(
        "# Under each file: where a path in code is, and its definition. See `xtask/src/compare_rustc/bodies.rs`\n",
    );
    let mut file = "";
    for ((own_file, place), target) in found {
        if own_file != file {
            file = own_file;
            writeln!(text, "@{file}").expect("write to a string");
        }
        let target = places.get(target).unwrap_or(target);
        writeln!(text, "{place} {target}").expect("write to a string");
    }
    std::fs::create_dir_all(SAVED).map_err(|e| failed(SAVED, e))?;
    let path = Path::new(SAVED).join(format!("{package}.txt"));
    std::fs::write(&path, text).map_err(|e| failed(path.display(), e))?;
    println!("{}: {} paths", path.display(), found.len());
    Ok(())
}

pub fn saved(package: &str) -> Result<Bodies, XtaskError> {
    let path = Path::new(SAVED).join(format!("{package}.txt"));
    let text = std::fs::read_to_string(&path).map_err(|e| failed(path.display(), e))?;
    let mut found = Bodies::new();
    let mut file = "";
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        if let Some(name) = line.strip_prefix('@') {
            file = name;
            continue;
        }
        let (place, target) = line
            .split_once(' ')
            .ok_or_else(|| failed(path.display(), format!("cannot read line `{line}`")))?;
        found.insert((file.to_string(), place.to_string()), target.to_string());
    }
    Ok(found)
}

/// What ploke says about a path.
#[derive(Debug, Clone)]
pub enum Said {
    /// The target by the name that rustc has for it. `None` if a macro made it, which rustc puts elsewhere.
    Link {
        target: Option<String>,
        /// The name of the item, if an impl of a trait has it. rustc names the trait instead.
        in_impl: Option<String>,
    },
    /// Something in another package, which has this name if the types were asked.
    Outside(Option<String>),
    /// One of these, and nothing else.
    OneOf(Vec<Said>),
    Gap(&'static str),
}

/// Whether what ploke says is what rustc says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Judged {
    Wrong,
    /// The two have different names for it.
    NotCompared,
    Same,
}

#[derive(Debug, Default)]
pub struct Difference {
    pub same: usize,
    /// The one of rustc is in the list of ploke.
    pub listed: usize,
    /// Both say that it leads out of the package, by the cause that ploke gives.
    pub outside: BTreeMap<&'static str, usize>,
    /// ploke has no link, by cause.
    pub missing: BTreeMap<&'static str, Vec<(Place, String)>>,
    /// ploke has a link, and rustc nothing at this place.
    pub unknown: Vec<(Place, String)>,
    /// A struct behind an alias, or an item that a macro made: the two have different names for it.
    pub not_compared: usize,
    /// rustc has an item of the package at a place where ploke has no path: in the text of a macro call, or not.
    pub in_macros: usize,
    pub unseen: Vec<(Place, String)>,
    pub wrong: Vec<(Place, String, String)>,
}

impl Said {
    fn judge(&self, wanted: &str) -> Judged {
        match self {
            Said::Link { .. } if wanted == "Self" => Judged::Same,
            Said::Link { .. } if wanted.ends_with(ALIAS) => Judged::NotCompared,
            Said::Link {
                target: None,
                in_impl: None,
            } => Judged::NotCompared,
            Said::Link { target, in_impl } => {
                let is_of_trait = in_impl
                    .as_ref()
                    .is_some_and(|name| is_trait_item(wanted, name));
                match target.as_deref() == Some(wanted) || is_of_trait {
                    true => Judged::Same,
                    false => Judged::Wrong,
                }
            }
            Said::Outside(_) if is_here(wanted) => Judged::Wrong,
            Said::Outside(package) if !is_in(wanted, package.as_deref()) => Judged::Wrong,
            Said::Outside(_) => Judged::Same,
            Said::OneOf(all) => {
                let best = all.iter().map(|one| one.judge(wanted)).max();
                best.unwrap_or(Judged::Wrong)
            }
            Said::Gap(_) => Judged::NotCompared,
        }
    }

    fn text(&self) -> String {
        match self {
            Said::Link { target, .. } => target.clone().unwrap_or_default(),
            Said::Outside(None) => "outside".to_string(),
            Said::Outside(Some(package)) => format!("outside, in {package}"),
            Said::OneOf(all) => all.iter().map(Said::text).join(" | "),
            Said::Gap(cause) => cause.to_string(),
        }
    }
}

pub fn compare(rustc: &Bodies, ploke: &BTreeMap<Place, Said>, calls: &[Place]) -> Difference {
    let mut found = Difference::default();
    for (place, said) in ploke {
        let wanted = rustc.get(place).map(|target| target.trim_end_matches(TYPE));
        match (wanted, said) {
            (None, Said::Link { target, .. }) => {
                let target = target.clone().unwrap_or_default();
                found.unknown.push((place.clone(), target));
            }
            (None, _) => {}
            (Some(wanted), Said::Outside(package))
                if !is_here(wanted) && is_in(wanted, package.as_deref()) =>
            {
                let which = if is_ours(wanted) {
                    "a name in another member"
                } else {
                    "outside"
                };
                *found.outside.entry(which).or_default() += 1;
            }
            (Some(wanted), Said::Link { .. } | Said::Outside(_) | Said::OneOf(_)) => {
                match (said.judge(wanted), said) {
                    (Judged::Same, Said::OneOf(_)) => found.listed += 1,
                    (Judged::Same, _) => found.same += 1,
                    (Judged::NotCompared, _) => found.not_compared += 1,
                    (Judged::Wrong, _) => {
                        let wrong = (place.clone(), wanted.to_string(), said.text());
                        found.wrong.push(wrong);
                    }
                }
            }
            (Some(wanted), Said::Gap(cause)) => {
                if is_ours(wanted) {
                    let all = found.missing.entry(cause).or_default();
                    all.push((place.clone(), wanted.to_string()));
                } else {
                    *found.outside.entry(cause).or_default() += 1;
                }
            }
        }
    }
    let calls: HashMap<&str, Vec<_>> = calls
        .iter()
        .filter_map(|(file, place)| Some((&file[..], ends(place)?)))
        .into_group_map();
    for (place, wanted) in rustc {
        if ploke.contains_key(place)
            || wanted.ends_with(TYPE)
            || wanted.ends_with(ALIAS)
            || !is_ours(wanted)
        {
            continue;
        }
        let own = ends(&place.1);
        let calls = calls.get(&place.0[..]).into_iter().flatten();
        let is_inside = |(start, end): &((usize, usize), (usize, usize))| {
            own.is_some_and(|own| *start <= own.0 && own.1 <= *end)
        };
        match calls.into_iter().any(is_inside) {
            true => found.in_macros += 1,
            false => found.unseen.push((place.clone(), wanted.clone())),
        }
    }
    found
}

/// The calls `x.name()`, by how much of ploke's answer rustc confirms. Of one in the impl of a trait it names only the
/// trait. `whole` is from [`read_whole_paths`].
pub fn judge_methods<'c>(
    rustc: &Bodies,
    whole: &'c Bodies,
    ploke: &'c Code,
) -> Vec<(&'c Place, &'static str)> {
    let judge = |place: &Place, path: &[String]| {
        let said = &ploke.said[place];
        match said {
            Said::Gap(_) => return "open",
            Said::OneOf(_) => return "one of a list",
            Said::Link { .. } | Said::Outside(_) => {}
        }
        let Some(wanted) = rustc.get(place).map(|name| name.trim_end_matches(TYPE)) else {
            return "known, rustc says nothing";
        };
        match (said.judge(wanted), said) {
            (Judged::Wrong, _) => "known, WRONG",
            (Judged::NotCompared, _) => "known, not compared",
            (Judged::Same, Said::Link { target, .. }) if target.as_deref() == Some(wanted) => {
                "known, same item"
            }
            (Judged::Same, Said::Link { .. }) => "known, same trait",
            (Judged::Same, _) => match whole.get(place) {
                Some(whole) => judge_path(path, whole),
                None => "known, same package",
            },
        }
    };
    let methods = ploke.methods.iter();
    methods
        .map(|(place, path)| (place, judge(place, path)))
        .collect()
}

/// The same for a method in another package. rustc says in which module an impl is, and not for which type.
fn judge_path(path: &[String], whole: &str) -> &'static str {
    let names: Vec<_> = whole.split("::").collect();
    let ([_, modules @ .., holder, name], [_, home @ .., of, own]) = (&names[..], path) else {
        return "known, same package";
    };
    if name != own {
        return "known, WRONG";
    }
    if !holder.starts_with("{impl") {
        return match holder == of {
            true => "known, same trait",
            false => "known, WRONG",
        };
    }
    let home: Vec<&str> = match home {
        [home] if home == "primitive" => match &of[..] {
            "bool" | "char" | "str" | "slice" | "array" | "f32" | "f64" => vec![of],
            "pointer" => vec!["ptr"],
            _ => vec!["num"],
        },
        home => home.iter().map(String::as_str).collect(),
    };
    match home.is_empty() {
        true => "known, same package",
        false if modules.starts_with(&home) => "known, same module",
        false => "known, another module",
    }
}

/// Whether rustc names the item `name` of a trait. Of a trait of another package only that is known.
fn is_trait_item(wanted: &str, name: &str) -> bool {
    match wanted.starts_with("crate") || wanted.starts_with(MEMBER) {
        true => wanted.ends_with(&format!("::{name}")),
        // The item of another impl, which is known by its place, would be a wrong link
        false => !is_here(wanted),
    }
}

/// Whether the item that rustc has in the package `wanted` can be in the one that ploke names. All of `std` has one name.
pub fn is_in(wanted: &str, package: Option<&str>) -> bool {
    const STD: [&str; 3] = ["core", "alloc", "std"];
    package.is_none_or(|own| own == wanted || own == "std" && STD.contains(&wanted))
}

fn is_here(target: &str) -> bool {
    // An impl item is known by its place
    is_ours(target) && !target.starts_with(MEMBER)
}

/// Also in another member of the workspace.
fn is_ours(target: &str) -> bool {
    target.starts_with("crate") || target.starts_with(MEMBER) || target.contains(".rs:")
}

/// Whether `text` is this path, which can have generic arguments and a type in front. A parameter `self` has the type `Self`.
fn is_text_of(text: &str, path: &[String]) -> bool {
    if text == "self" && path == ["Self"] {
        return true;
    }

    let is_name = |c: char| c.is_alphanumeric() || c == '_';
    let mut names = text.split(|c| !is_name(c)).filter(|name| !name.is_empty());
    let path = match Front::of(path) {
        // The text has `$crate` for the name of the library.
        (Front::Crate, path) => path.get(1..).unwrap_or_default(),
        (Front::Nothing | Front::Colons | Front::Root | Front::Packages | Front::Scope, path) => {
            path
        }
    };
    let is_edge = |c: Option<char>| c.is_some_and(|c| is_name(c) || "<>:$!)]}".contains(c));
    is_edge(text.chars().next())
        && is_edge(text.chars().last())
        && path
            .iter()
            .all(|name| names.any(|own| own == name.trim_start_matches("r#")))
}

/// Line and column of both ends of `12:5-12:9`.
fn ends(place: &str) -> Option<((usize, usize), (usize, usize))> {
    let point = |text: &str| {
        let (line, column) = text.split_once(':')?;
        Some((line.parse().ok()?, column.parse().ok()?))
    };
    let (start, end) = place.split_once('-')?;
    Some((point(start)?, point(end)?))
}

/// The text of a file, for the line and column of a byte.
pub struct Lines {
    text: String,
    starts: Vec<usize>,
}

impl Lines {
    pub fn read(file: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(file).ok()?;
        let after = text.match_indices('\n').map(|(at, _)| at + 1);
        let starts = [0].into_iter().chain(after).collect();
        Some(Self { text, starts })
    }

    pub fn point(&self, byte: usize) -> Option<String> {
        let line = self.starts.partition_point(|start| *start <= byte);
        let column = self.text.get(self.starts[line - 1]..byte)?.chars().count() + 1;
        Some(format!("{line}:{column}"))
    }
}

/// The files that were read.
#[derive(Default)]
pub struct Texts(HashMap<PathBuf, Option<Lines>>);

impl Texts {
    fn point(&mut self, file: &Path, byte: usize) -> Option<String> {
        let lines = self.0.entry(file.to_path_buf());
        let lines = lines.or_insert_with(|| Lines::read(file));
        lines.as_ref()?.point(byte)
    }
}

/// The item that a call leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Here {
        /// The name of its trait, if a trait of the package or an impl of one has it.
        of_trait: Option<String>,
        name: String,
        /// The type that has the impl, if that is not one for any type.
        of: Option<Shape>,
        /// The module that has its impl, below the root of the package.
        module: Option<String>,
    },
    Outside(Vec<String>),
    Other,
}

#[derive(Default)]
pub struct Code {
    /// The types of the expressions in the library.
    pub types: AllSaid,
    /// What ploke says about each path in the code of the library.
    pub said: BTreeMap<Place, Said>,
    pub calls: Vec<Place>,
    /// Each `x.name()`, with what it can lead to if that is all.
    pub method_calls: BTreeMap<Place, Option<Vec<Target>>>,
    /// The places in `said` that are calls `x.name()`, with the path of the method if it is in another package.
    pub methods: BTreeMap<Place, Vec<String>>,
    /// Names whose place does not have their text, and how many were looked at.
    pub misplaced: Vec<String>,
    pub places: usize,
    /// Links in code that a macro made. It is in no file, so these are not compared.
    pub made: usize,
    pub functions: Vec<Function>,
    /// The types of the package with a `Drop` of their own, by that method.
    pub drops: HashMap<AnyNodeId, String>,
    /// What is known of the packages that this one uses, if they were read.
    pub packages: Option<Arc<StdRecord>>,
}

/// `add`: puts what is known of the packages that this one uses into the graph, if they are asked too.
pub fn of_ploke(
    dir: &Path,
    add: impl FnOnce(&mut ParsedCodeGraph) -> Result<(), XtaskError>,
) -> Result<Code, XtaskError> {
    let package = dir.display();
    let output = parse_crate_with_packages(dir, known_packages()?);
    let mut output = output.map_err(|e| failed(&package, e))?;
    let mut graph = output
        .extract_merged_graph()
        .ok_or_else(|| failed(&package, "no graph"))?;
    let trees = output.extract_module_trees();
    add(&mut graph)?;
    let library = Library::read(dir, &graph, &trees)?;
    let context = graph.crate_context.as_ref();
    let packages = context.and_then(|context| context.used.packages.clone());
    let found = resolve_types_and_bodies(&graph, &trees);
    let (_, code) = found.map_err(|e| failed(&package, e))?;
    let impls = impls_of(&graph, &trees).map_err(|e| failed(&package, e))?;
    let elsewhere = Elsewhere {
        has_records: packages.is_some(),
        ..Elsewhere::default()
    };
    let mut code = library.code(code, &impls, &elsewhere)?;
    code.packages = packages;
    Ok(code)
}

/// The items of other members of the workspace that ploke can name.
#[derive(Default)]
pub struct Elsewhere {
    names: HashMap<AnyNodeId, String>,
    of_trait: HashMap<AnyNodeId, String>,
    types: HashMap<AnyNodeId, String>,
    /// The name of each method, without the path.
    methods: HashMap<AnyNodeId, String>,
    /// Whether the records of the packages that are used were asked too.
    has_records: bool,
}

impl Elsewhere {
    /// `package` is the name of the crate.
    pub fn add(&mut self, package: &str, library: &Library<'_>) {
        let names = library.names.iter();
        let names = names.map(|(id, name)| (*id, name_in(package, name)));
        self.names.extend(names);
        self.methods.extend(typed::methods_of(library.graph));
        let of_trait = library.of_trait.iter();
        self.of_trait
            .extend(of_trait.map(|(id, name)| (*id, name.clone())));
        for node in library.graph.defined_types() {
            if let Some(path) = library.path_of(node.any_id()) {
                let path = path.replacen("crate", package, 1);
                let name = format!("{path}::{}", node.name());
                self.types.insert(node.any_id(), name);
            }
        }
    }
}

/// Where the methods of a library are.
#[derive(Default)]
struct Targets {
    /// The name of the trait of each, of the package or not.
    in_trait: HashMap<AnyNodeId, String>,
    has_impl: HashMap<AnyNodeId, Shape>,
    in_module: HashMap<AnyNodeId, String>,
}

impl Targets {
    fn of(library: &Library<'_>, types: &typed::Names<'_, '_>) -> Self {
        let graph = library.graph;
        let mut found = Self::default();
        for node in graph.traits() {
            let methods = node.methods.iter();
            let methods = methods.map(|own| (AnyNodeId::from(own.id), node.name.clone()));
            found.in_trait.extend(methods);
        }
        let all_types: HashMap<_, &TypeNode> = graph
            .type_graph()
            .iter()
            .map(|node| (node.id(), node))
            .collect();
        for node in graph.impls() {
            let written = node
                .trait_type
                .map(|id| stored_label(id.into(), &all_types));
            // `lazy_static::__Deref` is `std::ops::Deref`.
            let foreign = types.impls.foreign_trait_of(node.id);
            let name = foreign.and_then(|mut path| path.pop()).or(written);
            let module = library.parents.get(&node.id.into());
            let module = module.and_then(|id| library.tree.modules().get(id));
            let module = module.map(|module| module.path[1..].join("::"));
            for method in &node.methods {
                let id = AnyNodeId::from(method.id);
                found.in_trait.extend(name.clone().map(|name| (id, name)));
                found
                    .in_module
                    .extend(module.clone().map(|module| (id, module)));
                // Those of the tests are not in the library.
                if let Ok(site) = types.impls.site(CodeOwner::Method(method.id))
                    && let Some(ty) = types.impls.self_type(&site)
                    && !matches!(ty, Ty::Param(_) | Ty::Assoc(_) | Ty::Open(_))
                {
                    found.has_impl.insert(id, types.shape(ty));
                }
            }
        }
        found
    }

    /// What `call` can lead to, if that is all.
    fn of_call(&self, call: &CodeUse) -> Option<Vec<Target>> {
        let target = |lead: &Lead| match &lead.to {
            LeadTo::Item(target) => {
                let id = AnyNodeId::from(*target);
                Target::Here {
                    of_trait: self.in_trait.get(&id).cloned(),
                    name: call.path.join("::"),
                    of: self.has_impl.get(&id).cloned(),
                    module: self.in_module.get(&id).cloned(),
                }
            }
            LeadTo::Outside(path) => Target::Outside(path.clone()),
            _ => Target::Other,
        };
        match &call.leads {
            Answer::All(found) => Some(Lead::named_in(found).iter().map(target).collect()),
            // "There is no such method" is an answer too, and in code that compiles a wrong one.
            Answer::AtLeast(more) if more.gaps().contains(&BodyCause::NoSuchItem) => {
                Some(Vec::new())
            }
            Answer::AtLeast(_) => None,
        }
    }
}

/// The library of a package, and what rustc calls its items.
pub struct Library<'g> {
    /// The folder that the files of rustc are in.
    dir: &'g Path,
    graph: &'g ParsedCodeGraph,
    trees: &'g [ModuleTree],
    tree: &'g ModuleTree,
    parents: HashMap<AnyNodeId, ModuleNodeId>,
    /// The impl or trait of each of its items.
    inside: HashMap<AnyNodeId, AnyNodeId>,
    spans: HashMap<AnyNodeId, ItemSpan>,
    names: HashMap<AnyNodeId, String>,
    /// The name of each item in an impl of a trait.
    of_trait: HashMap<AnyNodeId, String>,
}

impl<'g> Library<'g> {
    pub fn read(
        dir: &'g Path,
        graph: &'g ParsedCodeGraph,
        trees: &'g [ModuleTree],
    ) -> Result<Self, XtaskError> {
        let tree = graph
            .library_tree(trees)
            .ok_or_else(|| failed(dir.display(), "no library"))?;
        let mut found = Self {
            dir,
            graph,
            trees,
            tree,
            parents: HashMap::new(),
            inside: HashMap::new(),
            spans: HashMap::new(),
            names: HashMap::new(),
            of_trait: HashMap::new(),
        };
        found.read_items();
        Ok(found)
    }

    /// The file and the lines of an item that stands in a file as it is, and not in what a macro made.
    pub fn lines_of(
        &self,
        id: AnyNodeId,
        texts: &mut Texts,
    ) -> Option<(PathBuf, RangeInclusive<usize>)> {
        let span = self.spans.get(&id)?.written()?;
        let file = self.file_of(id)?;
        let lines = [span.start, span.end].map(|byte| {
            let point = texts.point(&file, byte)?;
            point.split(':').next()?.parse().ok()
        });
        let [first, last]: [Option<usize>; 2] = lines;
        Some((file, first?..=last?))
    }

    fn path_of(&self, id: AnyNodeId) -> Option<String> {
        let module = self.tree.modules().get(self.parents.get(&id)?)?;
        Some(module.path.join("::"))
    }

    fn file_of(&self, id: AnyNodeId) -> Option<PathBuf> {
        let mut module = self.parents.get(self.inside.get(&id).unwrap_or(&id))?;
        loop {
            if let Some(file) = self.tree.modules().get(module)?.file_path() {
                return Some(file.clone());
            }
            module = self.parents.get(&module.as_any())?;
        }
    }

    fn name_of(&self, file: &Path) -> Option<String> {
        Some(file.strip_prefix(self.dir).ok()?.display().to_string())
    }

    fn add(&mut self, id: AnyNodeId, span: ItemSpan, name: &str) {
        self.spans.insert(id, span);
        if let Some(path) = self.path_of(id) {
            self.names.insert(id, format!("{path}::{name}"));
        }
    }

    fn read_items(&mut self) {
        let (graph, tree) = (self.graph, self.tree);
        for relation in tree.tree_relations().iter().map(|link| link.rel()) {
            if let SyntacticRelation::Contains { source, target } = relation {
                self.parents.insert(target.as_any(), *source);
            }
        }
        let mut add = |id: AnyNodeId, span: ItemSpan, name: &str| self.add(id, span, name);
        for node in graph.functions() {
            add(node.id.into(), node.span, &node.name);
        }
        for node in graph.consts() {
            add(node.id.into(), node.span, &node.name);
        }
        for node in graph.statics() {
            add(node.id.into(), node.span, &node.name);
        }
        for node in graph.macros() {
            add(node.id.into(), node.span, &node.name);
        }
        for node in graph.defined_types() {
            match node {
                TypeDefNode::Struct(node) => add(node.id.into(), node.span, &node.name),
                TypeDefNode::Union(node) => add(node.id.into(), node.span, &node.name),
                TypeDefNode::Enum(_) | TypeDefNode::TypeAlias(_) => {}
            }
        }
        for node in graph.defined_types() {
            if let TypeDefNode::Enum(node) = node
                && let Some(path) = self.path_of(node.id.into())
            {
                for variant in &node.variants {
                    // `enum Outcome<Rejected> { Rejected(Rejected) }` has two things with this path, the parameter first.
                    let is_param = |param: &GenericParamNode| match &param.kind {
                        GenericParamKind::Type { name, .. } => *name == variant.name,
                        _ => false,
                    };
                    let second = match node.generic_params.iter().any(is_param) {
                        true => "#1",
                        false => "",
                    };
                    let name = format!("{path}::{}::{}{second}", node.name, variant.name);
                    self.names.insert(variant.id.into(), name);
                }
            }
        }
        for node in graph.traits() {
            let path = self.path_of(node.id.into());
            let methods = node.methods.iter();
            let methods = methods.map(|item| (AnyNodeId::from(item.id), item.span, &item.name));
            let consts = node.assoc_consts.iter();
            for (id, span, name) in
                methods.chain(consts.map(|item| (item.id.into(), item.span, &item.name)))
            {
                self.spans.insert(id, span);
                self.inside.insert(id, node.id.into());
                if let Some(path) = &path {
                    self.names
                        .insert(id, format!("{path}::{}::{name}", node.name));
                }
            }
        }
        // An impl item is known by its place
        let mut by_place = Vec::new();
        for node in graph.impls() {
            let methods = node.methods.iter();
            let methods = methods.map(|item| (AnyNodeId::from(item.id), item.span, &item.name));
            let consts = node.assoc_consts.iter();
            for (id, span, name) in
                methods.chain(consts.map(|item| (item.id.into(), item.span, &item.name)))
            {
                self.spans.insert(id, span);
                self.inside.insert(id, node.id.into());
                by_place.push((id, span));
                if node.trait_type.is_some() {
                    self.of_trait.insert(id, name.clone());
                }
            }
        }
        let mut texts = Texts::default();
        for (id, span) in by_place {
            let place = self.file_of(id).and_then(|file| {
                let end = texts.point(&file, span.written()?.end)?;
                Some(format!("{}:{end}", self.name_of(&file)?))
            });
            self.names.extend(place.map(|place| (id, place)));
        }
    }

    /// `impls` are those of each tree.
    pub fn code(
        &self,
        code: CodeReport<'_>,
        impls: &[Impls<'_>],
        elsewhere: &Elsewhere,
    ) -> Result<Code, XtaskError> {
        let (graph, trees, tree) = (self.graph, self.trees, self.tree);
        let Self { inside, spans, .. } = self;
        let mut texts = Texts::default();
        let mut place_of = |owner: BodyOwnerId, place: BodyPlace| {
            let owner = AnyNodeId::from(owner);
            let file = self.file_of(owner)?;
            let start = spans.get(&owner)?.written()?.start;
            let first = texts.point(&file, start + place.start as usize)?;
            let last = texts.point(&file, start + place.end as usize)?;
            Some((self.name_of(&file)?, format!("{first}-{last}")))
        };
        let functions = graph.functions().iter();
        let functions = functions.map(|node| (AnyNodeId::from(node.id), node.name.clone()));
        let methods = graph.impls().iter().flat_map(|node| &node.methods);
        let methods = methods.chain(graph.traits().iter().flat_map(|node| &node.methods));
        let methods = methods.map(|node| (AnyNodeId::from(node.id), node.name.clone()));
        let function_names: HashMap<_, _> = functions.chain(methods).collect();
        // rustc was asked about the library only
        let reports = code.bodies.into_iter();
        let reports = reports.filter(|report| self.file_of(report.owner.into()).is_some());

        // Also the files of tests and examples
        let modules: HashMap<_, _> = graph.modules().iter().map(|node| (node.id, node)).collect();
        let links = trees.iter().flat_map(|tree| tree.tree_relations());
        let around: HashMap<AnyNodeId, ModuleNodeId> = links
            .filter_map(|link| match link.rel() {
                SyntacticRelation::Contains { source, target } => Some((target.as_any(), *source)),
                _ => None,
            })
            .collect();
        let file_in_any = |id: AnyNodeId| {
            let mut module = around.get(inside.get(&id).unwrap_or(&id))?;
            loop {
                if let Some(file) = modules.get(module)?.file_path() {
                    return Some(file.clone());
                }
                module = around.get(&module.as_any())?;
            }
        };
        let mut code = Code::default();
        let made_texts: HashMap<_, _> = graph
            .macro_calls()
            .iter()
            .filter_map(|call| Some((call.id, call.made_text.as_deref()?)))
            .collect();
        for body in &graph.graph.codes {
            let owner = AnyNodeId::from(body.owner);
            let Some(span) = spans.get(&owner) else {
                continue;
            };
            let written = file_in_any(owner).and_then(|file| std::fs::read_to_string(file).ok());
            let (text, start) = match *span {
                ItemSpan::Written { place, .. } => (written.as_deref(), place.range().start),
                ItemSpan::Made { call, start, .. } => {
                    (made_texts.get(&call).copied(), start as usize)
                }
            };
            let paths = body.paths.iter().map(|(id, path)| {
                let names = path.names.iter().map(|name| body.text(*name).to_string());
                (body.place_of(id), names.collect_vec())
            });
            let calls = body.method_calls.iter().map(|(id, call)| {
                let name = body.text(call.name).to_string();
                (body.sign(id.expr()), vec![name])
            });
            let made = places_of_calls(body);
            let written = paths
                .chain(calls)
                .filter(|(place, _)| !made.contains(place));
            for (place, names) in written {
                let range = start + place.start as usize..start + place.end as usize;
                let found = text.and_then(|text| text.get(range));
                code.places += 1;
                if !found.is_some_and(|found| is_text_of(found, &names)) {
                    code.misplaced.push(format!("{owner} {names:?} {found:?}"));
                }
            }
        }
        let own = trees.iter().position(|other| other.root() == tree.root());
        let mut types = typed::Names::new(
            graph,
            &impls[own.expect("the library is one of them")],
            |id| self.path_of(id),
        );
        types.elsewhere.clone_from(&elsewhere.types);
        let others = elsewhere.methods.iter();
        types
            .methods
            .extend(others.map(|(id, name)| (*id, name.clone())));
        let targets = Targets::of(self, &types);
        let drops = graph.impls().iter().flat_map(|node| &node.methods);
        let drops = drops.filter(|method| method.name == "drop");
        code.drops = drops
            .filter_map(|method| {
                let id = AnyNodeId::from(method.id);
                match targets.has_impl.get(&id)? {
                    Shape::Named(path, _) => Some((id, last_of(path).to_string())),
                    _ => None,
                }
            })
            .collect();
        for report in reports {
            let made = places_of_calls(report.code);
            typed::add(&mut code.types, &report, &types, &made, |place| {
                place_of(report.owner, place)
            });
            let calls = made.iter().filter_map(|call| place_of(report.owner, *call));
            code.calls.extend(calls);
            let whole = spans.get(&report.owner.into());
            let whole = whole.and_then(|span| span.written());
            let whole = whole.map(|span| BodyPlace {
                start: 0,
                end: (span.end - span.start) as u32,
            });
            if let Some((file, place)) = whole.and_then(|whole| place_of(report.owner, whole))
                && let Some((first, last)) = ends(&place)
                && let Some(name) = function_names.get(&report.owner.into())
            {
                let drops = report.uses.iter().filter(|one| one.kind == UseKind::Drop);
                let (mut dropped, mut has_open_drop) = (HashSet::new(), false);
                for one in drops {
                    let found = match &one.leads {
                        Answer::All(found) => &found[..],
                        Answer::AtLeast(more) => {
                            has_open_drop = true;
                            &more.found[..]
                        }
                    };
                    dropped.extend(found.iter().filter_map(|lead| match &lead.to {
                        LeadTo::Item(id) => code.drops.get(&AnyNodeId::from(*id)).cloned(),
                        _ => None,
                    }));
                }
                code.functions.push(Function {
                    dropped,
                    has_open_drop,
                    has_gap: report
                        .uses
                        .iter()
                        .any(|one| matches!(one.leads, Answer::AtLeast(_))),
                    file,
                    lines: first.0..=last.0,
                    name: name.clone(),
                    uses: report
                        .uses
                        .iter()
                        .filter_map(|one| named(one, &made, &function_names))
                        .collect(),
                });
            }
            for one in report.uses {
                if made.contains(&one.place) {
                    let is_link = matches!(&one.leads, Answer::All(found) if only_item(Lead::named_in(found)).is_ok());
                    code.made += usize::from(is_link);
                    continue;
                }
                // The types of other code are not compared, and rustc has no path for an operator.
                if matches!(
                    one.kind,
                    UseKind::Type
                        | UseKind::Impl
                        | UseKind::Operator
                        | UseKind::Deref
                        | UseKind::Drop
                        | UseKind::MacroCall
                ) {
                    continue;
                }
                let said_of = |lead: &Lead| match &lead.to {
                    LeadTo::Item(target) => {
                        let id = AnyNodeId::from(*target);
                        Said::Link {
                            target: self.names.get(&id).cloned(),
                            in_impl: self.of_trait.get(&id).cloned(),
                        }
                    }
                    LeadTo::Elsewhere(target) => {
                        let id = AnyNodeId::from(*target);
                        Said::Link {
                            target: elsewhere.names.get(&id).cloned(),
                            in_impl: elsewhere.of_trait.get(&id).cloned(),
                        }
                    }
                    // A path that is written can go through another package than the one that has the item.
                    LeadTo::Outside(path)
                        if elsewhere.has_records && one.kind == UseKind::MethodCall =>
                    {
                        Said::Outside(path.first().cloned())
                    }
                    LeadTo::Outside(_) => Said::Outside(None),
                    LeadTo::InCode | LeadTo::Foreign(_) => Said::Gap("in the code"),
                };
                let said_of_all = |found: &[Lead]| match Lead::named_in(found) {
                    [lead] => said_of(lead),
                    all => Said::OneOf(all.iter().map(said_of).collect()),
                };
                let said = match &one.leads {
                    Answer::All(found) => said_of_all(found),
                    // The constant is known, and what it holds is not.
                    Answer::AtLeast(more) => match more.gaps() {
                        [BodyCause::OfValue] if !more.found.is_empty() => said_of_all(&more.found),
                        gaps => Said::Gap(gaps[0].label()),
                    },
                };
                let place = place_of(report.owner, one.place);
                if one.kind == UseKind::MethodCall
                    && let Some(place) = &place
                {
                    code.method_calls
                        .insert(place.clone(), targets.of_call(&one));
                }
                code.made += usize::from(place.is_none() && matches!(said, Said::Link { .. }));
                if one.kind == UseKind::MethodCall {
                    let path = match &one.leads {
                        Answer::All(found) => match Lead::named_in(found) {
                            [
                                Lead {
                                    to: LeadTo::Outside(path),
                                    ..
                                },
                            ] => path.to_vec(),
                            _ => Vec::new(),
                        },
                        Answer::AtLeast(_) => Vec::new(),
                    };
                    code.methods
                        .extend(place.clone().map(|place| (place, path)));
                }
                code.said.extend(place.map(|place| (place, said)));
            }
        }
        Ok(code)
    }
}

/// Those of the macro calls that are written in the code. What a macro makes has the place of its call.
fn places_of_calls(code: &syn_parser::parser::code::Code) -> HashSet<BodyPlace> {
    let calls = code.macro_calls.iter();
    calls.map(|(id, _)| code.place_of(id)).collect()
}

fn named(
    one: &CodeUse<'_>,
    calls: &HashSet<BodyPlace>,
    names: &HashMap<AnyNodeId, String>,
) -> Option<Named> {
    if matches!(
        one.kind,
        UseKind::Type | UseKind::Impl | UseKind::Literal | UseKind::Pattern
    ) {
        return None;
    }
    let is_inside = |call: &BodyPlace| call.start <= one.place.start && one.place.end <= call.end;
    let found = match &one.leads {
        Answer::All(found) => &found[..],
        Answer::AtLeast(more) => &more.found[..],
    };
    let outside = found.iter().filter_map(|lead| match &lead.to {
        LeadTo::Outside(path) => Some(path.join("::")),
        _ => None,
    });
    let items = found.iter().filter_map(|lead| match &lead.to {
        LeadTo::Item(id) => names.get(&AnyNodeId::from(*id)).cloned(),
        _ => None,
    });
    Some(Named {
        items: items.collect(),
        kind: one.kind,
        written: one.path.join("::"),
        is_known: matches!(one.leads, Answer::All(_)),
        outside: outside.collect(),
        in_macro: calls.iter().any(is_inside),
    })
}

fn last_of(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

/// A function with what its code uses.
pub struct Function {
    pub file: String,
    /// With its attributes.
    pub lines: RangeInclusive<usize>,
    pub name: String,
    pub uses: Vec<Named>,
    /// The types of the package whose own `Drop` can run there.
    pub dropped: HashSet<String>,
    /// Whether it is not known for some value.
    pub has_open_drop: bool,
    /// Whether ploke says of anything in it that it is not known.
    pub has_gap: bool,
}

pub struct Named {
    pub kind: UseKind,
    pub written: String,
    pub is_known: bool,
    /// The paths in other packages that it leads to.
    pub outside: Vec<String>,
    /// Those in this one.
    pub items: Vec<String>,
    pub in_macro: bool,
}

/// The one item of the package that is meant, or what there is instead.
fn only_item(found: &[Lead]) -> Result<BodyTargetId, &'static str> {
    match found {
        [Lead { to, .. }] => match to {
            LeadTo::Item(id) => Ok(*id),
            LeadTo::Outside(_) | LeadTo::Elsewhere(_) => Err("outside"),
            LeadTo::InCode | LeadTo::Foreign(_) => Err("in the code"),
        },
        _ => Err("one of several"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A wrong link into the impl of a trait must not count as the item of the trait
    #[test]
    fn wrong_links_are_found() {
        let place = ("src/a.rs".to_string(), "3:5-3:9".to_string());
        let result = |rustc: &str, target: &str, in_impl: Option<&str>| {
            let rustc = Bodies::from([(place.clone(), rustc.to_string())]);
            let said = Said::Link {
                target: Some(target.to_string()),
                in_impl: in_impl.map(str::to_string),
            };
            let found = compare(&rustc, &BTreeMap::from([(place.clone(), said)]), &[]);
            (found.same, found.wrong.len())
        };
        assert_eq!(result("crate::go", "crate::go", None), (1, 0));
        assert_eq!(result("crate::go", "crate::other", None), (0, 1));
        assert_eq!(result("core", "crate::go", None), (0, 1));
        let own = ("src/a.rs:9:6", Some("area"));
        assert_eq!(result("crate::Shape::area", own.0, own.1), (1, 0));
        assert_eq!(result("core", own.0, own.1), (1, 0));
        assert_eq!(result("crate::Shape::size", own.0, own.1), (0, 1));
        assert_eq!(result("src/a.rs:20:6", own.0, own.1), (0, 1));
        let outside = |rustc: &str, package: &str| {
            let rustc = Bodies::from([(place.clone(), rustc.to_string())]);
            let said = Said::Outside(Some(package.to_string()));
            let found = compare(&rustc, &BTreeMap::from([(place.clone(), said)]), &[]);
            found.wrong.len()
        };
        assert_eq!(outside("alloc", "std"), 0);
        assert_eq!(outside("bytes", "bytes"), 0);
        assert_eq!(outside("bytes", "std"), 1);
        assert_eq!(outside("crate::go", "std"), 1);
    }

    /// rustc says `Outcome::Rejected#1` for the second thing with that path. Only types share names with variants.
    #[test]
    fn a_variant_can_have_the_name_of_a_parameter() {
        let folder = tempfile::tempdir().expect("a folder");
        let code =
            "--- src/lib.rs\npub enum Outcome<To, Rejected> { Advanced(To), Rejected(Rejected) }
            pub enum Sized<const Large: usize> { Large([u8; Large]) }";
        crate::compare_rustc::reach::write_case(folder.path(), code).expect("a package");
        let output = parse_crate_with_packages(folder.path(), known_packages().expect("records"));
        let mut output = output.expect("it parses");
        let graph = output.extract_merged_graph().expect("a graph");
        let trees = output.extract_module_trees();
        let library = Library::read(folder.path(), &graph, &trees).expect("a library");
        let names = library
            .names
            .values()
            .map(|name| name.replace("crate::", ""));
        let names: std::collections::BTreeSet<_> = names.collect();
        let wanted = ["Outcome::Advanced", "Outcome::Rejected#1", "Sized::Large"];
        assert_eq!(names.iter().collect::<Vec<_>>(), wanted);
    }

    #[test]
    fn places_are_read() {
        let place = place_of("src/a.rs:3:5: 4:9 (#0),");
        assert_eq!(place, Some(("src/a.rs".to_string(), "3:5-4:9".to_string())));
        assert_eq!(place_of("src/a.rs:3:5: 4:9 (#12),"), None);
    }

    /// What rustc confirms only in part is not counted as confirmed.
    #[test]
    fn known_methods_are_counted_by_what_rustc_confirms() {
        let link = |target: &str, name: Option<&str>| Said::Link {
            target: Some(target.to_string()),
            in_impl: name.map(str::to_string),
        };
        let ours = [
            (
                link("crate::A::go", None),
                "crate::A::go",
                "known, same item",
            ),
            (link("crate::A::go", None), "crate::B::go", "known, WRONG"),
            (
                link("lib.rs:3:1-3:9", Some("go")),
                "crate::Go::go",
                "known, same trait",
            ),
            (Said::Outside(None), "crate::A::go", "known, WRONG"),
            (Said::Outside(None), "core", "known, same package"),
            (Said::Outside(None), "", "known, rustc says nothing"),
            (Said::Gap("doubt"), "core", "open"),
        ];
        for (said, wanted, answer) in ours {
            let place = ("lib.rs".to_string(), "1:1-1:3".to_string());
            let mut code = Code::default();
            code.methods.insert(place.clone(), Vec::new());
            code.said.insert(place.clone(), said);
            let mut rustc = Bodies::new();
            if !wanted.is_empty() {
                rustc.insert(place.clone(), wanted.to_string());
            }
            let whole = Bodies::new();
            assert_eq!(judge_methods(&rustc, &whole, &code), [(&place, answer)]);
        }
        for (path, whole, answer) in [
            (
                "std::clone::Clone::clone",
                "core::clone::Clone::clone",
                "same trait",
            ),
            (
                "std::clone::Clone::clone",
                "alloc::rc::{impl#9}::clone",
                "another module",
            ),
            (
                "std::option::Option::map",
                "core::option::{impl#0}::map",
                "same module",
            ),
            (
                "std::option::Option::map",
                "core::iter::Iterator::map",
                "WRONG",
            ),
            (
                "std::option::Option::map",
                "core::result::{impl#0}::map",
                "another module",
            ),
            (
                "std::primitive::f64::abs",
                "core::f64::{impl#0}::abs",
                "same module",
            ),
            (
                "std::primitive::u8::pow",
                "core::num::{impl#6}::pow",
                "same module",
            ),
            (
                "other::Lamp::on",
                "other::lamp::{impl#0}::on",
                "same package",
            ),
        ] {
            let path: Vec<_> = path.split("::").map(str::to_string).collect();
            assert_eq!(judge_path(&path, whole), format!("known, {answer}"));
        }
    }
}
