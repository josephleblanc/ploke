//! Which method `x.name()` means: ploke's answers, checked by rustc.
//!
//! For each type of a package and each name of a method, `fn ask(x: Lamp) { x.glow((), (), ..) }` stands in the module of
//! the type. No method has as many parameters, so rustc says where the one that it takes is defined.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use itertools::Itertools;
use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::{AnyNodeId, ItemSpan, MethodNodeId};
use syn_parser::resolve::impls::{AssocId, CodeOwner, Declared, Doubt, Method, StdRecord};
use syn_parser::resolve::module_tree::ModuleTree;

use super::asked::Around;
use super::impls::{
    ModulePlace, RustcError, check, own_types, parents, place_of, some_of, sources, with_std,
    write_questions,
};
use super::{XtaskError, copy_package, copy_place, failed, impls_of, known_to};

/// The most questions about one package for which ploke has a method, and for which it has none.
const MOST: (usize, usize) = (3000, 1500);

/// The most pairs of a type and a name in one package. If there are more, some for each type are taken.
const MOST_LOOKUPS: usize = 60_000;

/// The most types of one package.
const MOST_TYPES: usize = 1500;

const FORMS: [&str; 7] = [
    "{}",
    "&'static {}",
    "&'static mut {}",
    "&'static &'static {}",
    "::std::boxed::Box<{}>",
    "::std::rc::Rc<{}>",
    "::std::vec::Vec<{}>",
];

/// Names that also traits and types of `std` have.
const STANDARD: [&str; 16] = [
    "clone",
    "next",
    "fmt",
    "to_string",
    "into",
    "eq",
    "iter",
    "len",
    "as_ref",
    "borrow",
    "deref",
    "to_owned",
    "into_iter",
    "try_into",
    "map",
    "get",
];

/// The bytes of a method, or of the macro call that made it.
type Place = (PathBuf, std::ops::Range<usize>);

/// The type of an `x`, in code with these parameters.
#[derive(Debug, Clone)]
pub(super) struct Subject {
    pub(super) place: ModulePlace,
    pub(super) around: Around,
    pub(super) ty: String,
}

impl Subject {
    /// A function with an `x` of this type.
    fn function(&self, at: usize, code: &str) -> String {
        let Around {
            params, predicates, ..
        } = &self.around;
        format!(
            "pub fn ploke_ask{at}{params}(x: {}) {predicates} {{ {code} }}",
            self.ty
        )
    }
}

struct Question {
    ty: usize,
    name: String,
    answer: Answer,
}

/// `None` in place of a method is one that is not in the package.
enum Answer {
    One(Option<Place>),
    None,
    /// These, and only these if it `is_all`.
    Some {
        methods: Vec<Option<Place>>,
        is_all: bool,
        cause: String,
    },
}

#[derive(Default)]
pub struct Counts {
    pub one: usize,
    pub outside: usize,
    pub none: usize,
    /// Not sure, and what rustc takes is among the methods that ploke lists.
    pub first: usize,
    /// Not sure, and it is not.
    pub other: usize,
    pub wrong: Vec<String>,
    /// Those that ploke is not sure of, by the first cause.
    pub unknown: BTreeMap<String, Vec<String>>,
    pub refused: usize,
    /// Left out, as ploke found a method that is only there for tests.
    pub in_tests: usize,
    pub asked: usize,
    /// The time of one lookup.
    pub micros: u128,
}

impl Counts {
    /// The calls that rustc was asked about. ploke is asked about more: of names that are nowhere, rustc says nothing new.
    pub fn judged(&self) -> usize {
        let sure = self.one + self.outside + self.none + self.wrong.len();
        sure + self.first + self.other + self.refused
    }
}

/// `std`: also asks the records of the packages that this one uses.
pub fn compare(package: &str, std: Option<&StdRecord>) -> Result<Counts, XtaskError> {
    let folder = std::path::absolute("target/compare-methods");
    let folder = folder.map_err(|e| failed("target/compare-methods", e))?;
    std::fs::create_dir_all(&folder).map_err(|e| failed(folder.display(), e))?;
    let copy = copy_place(&folder, package)?;
    if copy.is_dir() {
        std::fs::remove_dir_all(&copy).map_err(|e| failed(copy.display(), e))?;
    }
    copy_package(package, &folder)?;
    // A build script says which code there is, so it runs before ploke reads the package.
    check(&copy)?;

    let types = with_graph(&copy, |graph, trees, tree| {
        let _ = trees;
        let types = own_types(graph, tree, &parents(tree));
        let types = types.into_iter().flat_map(|(place, fillings)| {
            let forms = fillings.into_iter().cartesian_product(FORMS);
            forms.map(move |(ty, form)| Subject {
                place: place.clone(),
                around: Around::default(),
                ty: form.replace("{}", &ty),
            })
        });
        Ok(some_of(types.collect(), MOST_TYPES))
    })?;
    let counts = judge(package, &copy, &types, std)?;
    std::fs::remove_dir_all(&copy).map_err(|e| failed(copy.display(), e))?;
    Ok(counts)
}

/// Asks for methods of each of `types` in `copy`, a package that Cargo can check.
pub(super) fn judge(
    package: &str,
    copy: &Path,
    types: &[Subject],
    std: Option<&StdRecord>,
) -> Result<Counts, XtaskError> {
    let places: Vec<ModulePlace> = types.iter().map(|of| of.place.clone()).collect();
    let sources = sources(&places)?;
    let all = (0..types.len()).collect_vec();
    let for_ploke = |at: usize| types[at].function(at, "");
    let lines = write_questions(&sources, &places, &all, "", for_ploke)?;
    let mut counts = Counts::default();
    let questions = questions(copy, types, &Added::new(&lines)?, std, &mut counts)?;

    let places = questions.iter().map(|asked| places[asked.ty].clone());
    let places = places.collect_vec();
    let units = vec!["()"; 40].join(", ");
    let for_rustc = |at: usize| {
        let Question { ty, name, .. } = &questions[at];
        with_std(&types[*ty].function(at, &format!("x.{name}({units});")))
    };
    let helper = "extern crate std as ploke_std;";
    let mut left = (0..questions.len()).collect_vec();
    let mut errors: BTreeMap<usize, Vec<RustcError>> = BTreeMap::new();
    let added = loop {
        let lines = write_questions(&sources, &places, &left, helper, for_rustc)?;
        errors.clear();
        for error in check(copy)? {
            let at = error.places.iter().find_map(|place| lines.get(place));
            let Some(at) = at else {
                return Err(failed(package, error.text));
            };
            errors.entry(*at).or_default().push(error);
        }
        // No method takes that many arguments, so each call has an error. Without one, rustc stopped before it at something
        // else, such as a name that is not there, and has to be asked again without that.
        let count = left.len();
        if !left.iter().all(|at| errors.contains_key(at)) {
            left.retain(|at| {
                let own = errors.get(at);
                own.is_none_or(|own| own.iter().all(is_about_method))
            });
        }
        if left.len() == count {
            break Added::new(&lines)?;
        }
    };
    if errors.is_empty() && !questions.is_empty() {
        return Err(failed(package, "rustc says nothing about any call"));
    }
    counts.refused += questions.len() - left.len();
    for (at, asked) in questions.iter().enumerate() {
        if left.binary_search(&at).is_err() {
            continue;
        }
        let Subject { ty, around, .. } = &types[asked.ty];
        let (params, predicates) = (&around.params, &around.predicates);
        let text = format!("({ty}).{}() {params} {predicates}", asked.name);
        let text = text.trim_end().to_string();
        let errors = errors.remove(&at).unwrap_or_default();
        let codes: BTreeSet<_> = errors.iter().filter_map(|e| e.code.as_deref()).collect();
        // The places of the method that rustc takes, from the name to the outermost macro call
        let taken = match codes.into_iter().collect_vec()[..] {
            ["E0061"] => {
                let places = errors[0].method.iter();
                Some(
                    places
                        .map(|(file, byte)| (file, added.original(file, *byte)))
                        .collect_vec(),
                )
            }
            ["E0599"] | ["E0624"] => None,
            _ => {
                counts.refused += 1;
                continue;
            }
        };
        let is_same = |method: &Option<Place>| match (method, &taken) {
            // "Outside" only says that it is none of the package.
            (own, None) => own.is_none() && matches!(asked.answer, Answer::One(_)),
            (None, Some(taken)) => !taken.iter().any(|(file, _)| file.starts_with(copy)),
            (Some((own, range)), Some(taken)) => taken
                .iter()
                .any(|(file, byte)| *file == own && range.contains(byte)),
        };
        let is_right = match &asked.answer {
            Answer::One(method) => is_same(method),
            Answer::None => taken.is_none(),
            Answer::Some {
                methods,
                is_all,
                cause,
            } => {
                let of_cause = counts.unknown.entry(cause.clone()).or_default();
                of_cause.push(text.clone());
                let has_it = methods.iter().any(is_same);
                match has_it {
                    true => counts.first += 1,
                    false => counts.other += 1,
                }
                has_it || !is_all || taken.is_none()
            }
        };
        if !is_right {
            let taken = taken.map(|places| {
                let mut places = places
                    .iter()
                    .map(|(file, byte)| format!("{}:{byte}", file.display()));
                places.join(" in ")
            });
            let answer = match &asked.answer {
                Answer::One(Some((file, range))) => format!("{}:{range:?}", file.display()),
                Answer::One(None) => "outside".to_string(),
                Answer::None => "none".to_string(),
                Answer::Some { methods, .. } => format!("one of {methods:?}"),
            };
            let taken = taken.unwrap_or("none".to_string());
            counts
                .wrong
                .push(format!("{text}\tploke {answer}\trustc {taken}"));
            continue;
        }
        match &asked.answer {
            Answer::One(Some(_)) => counts.one += 1,
            Answer::One(None) => counts.outside += 1,
            Answer::None => counts.none += 1,
            Answer::Some { .. } => {}
        }
    }
    let files = sources.iter();
    let restore = |(file, text): (&PathBuf, &String)| {
        std::fs::write(file, text).map_err(|e| failed(file.display(), e))
    };
    files.map(restore).collect::<Result<(), _>>()?;
    Ok(counts)
}

/// Whether rustc says which method it is, or that there is none.
fn is_about_method(error: &RustcError) -> bool {
    matches!(error.code.as_deref(), Some("E0061" | "E0599" | "E0624"))
}

pub(super) fn with_graph<T>(
    copy: &Path,
    read: impl FnOnce(&ParsedCodeGraph, &[ModuleTree], &ModuleTree) -> Result<T, XtaskError>,
) -> Result<T, XtaskError> {
    let error = |e: &dyn std::fmt::Display| failed(copy.display(), e);
    let (graph, trees) = super::asked::graph_of(copy)?;
    let tree = graph.library_tree(&trees);
    read(&graph, &trees, tree.ok_or_else(|| error(&"no library"))?)
}

/// Asks ploke for each type in the package and each name, and takes some of all kinds.
fn questions(
    copy: &Path,
    types: &[Subject],
    added: &Added,
    std: Option<&StdRecord>,
    counts: &mut Counts,
) -> Result<Vec<Question>, XtaskError> {
    let error = |e: &dyn std::fmt::Display| failed(copy.display(), e);
    with_graph(copy, |graph, trees, tree| {
        let at = trees.iter().position(|other| other.root() == tree.root());
        let context = graph.crate_context.as_ref();
        let known = match (context, std) {
            (Some(context), Some(std)) => Some(known_to(graph, context, std.clone())?),
            _ => None,
        };
        let impls = impls_of(graph, trees, known.as_ref()).map_err(|e| error(&e))?;
        let impls = &impls[at.expect("the tree is one of them")];
        let places = methods(graph, tree, added);
        let in_tests = in_tests(graph);
        let mut names: BTreeSet<&str> = STANDARD.into();
        let methods = graph.impls().iter().flat_map(|node| &node.methods);
        let of_traits = graph.traits().iter().flat_map(|node| &node.methods);
        names.extend(methods.chain(of_traits).map(|method| &method.name[..]));

        // A test can read a file of the library again (`tests/test_precedence.rs` of `syn`), and that is another item.
        let parents = parents(tree);
        let asked = graph.functions().iter();
        let asked = asked.filter(|node| parents.contains_key(&node.id.into()));
        let asked = asked.filter(|node| node.name.starts_with("ploke_ask"));
        let asked = asked.collect_vec();
        // One of so many, and for each type other ones
        let step = (asked.len() * names.len()).div_ceil(MOST_LOOKUPS);
        let mut found = Vec::new();
        let mut rest = Vec::new();
        let start = Instant::now();
        let mut slowest = Vec::new();
        for node in asked {
            let Some(number) = node.name.strip_prefix("ploke_ask") else {
                continue;
            };
            let number: usize = number.parse().map_err(|e| error(&e))?;
            let site = impls
                .site(CodeOwner::Function(node.id))
                .map_err(|e| error(&e))?;
            let ty = impls
                .type_at(&site, node.parameters[0].type_id)
                .map_err(|e| error(&e))?;
            for name in names.iter().skip(number % step).step_by(step) {
                let one = Instant::now();
                let answer = impls
                    .method(&site, &ty, *name, &[])
                    .map_err(|e| error(&e))?;
                slowest.push((one.elapsed(), number, *name));
                counts.asked += 1;
                let (all, gaps) = match &answer {
                    ploke_core::Answer::All(all) => (all, &[][..]),
                    ploke_core::Answer::AtLeast(some) => (&some.found, some.gaps()),
                };
                let mut ids = all
                    .methods
                    .iter()
                    .filter_map(|method| match method.declared {
                        Declared::Here(AssocId::Method(id)) => Some(id),
                        Declared::Here(AssocId::Const(_))
                        | Declared::Outside(_)
                        | Declared::Unnamed(_) => None,
                    });
                // rustc is asked about the package without its tests.
                if ids.any(|id| in_tests.contains(&id)) {
                    counts.in_tests += 1;
                    continue;
                }
                let place = |method: &Method| match &method.declared {
                    Declared::Here(AssocId::Method(id)) => places.get(id).cloned(),
                    Declared::Here(AssocId::Const(_))
                    | Declared::Outside(_)
                    | Declared::Unnamed(_) => None,
                };
                let because = gaps.iter().chain(&all.undecided).next();
                let some = || Answer::Some {
                    methods: all.methods.iter().map(place).collect(),
                    is_all: gaps.is_empty(),
                    cause: because.map(|doubt| impls.reason(doubt)).unwrap_or_default(),
                };
                let is_outside = all.methods.is_empty() && all.outside.is_some();
                let (answer, to) = match (all.one(), gaps) {
                    (Some(method), []) => (Answer::One(place(method)), &mut found),
                    (None, [Doubt::NothingFits]) => (Answer::None, &mut rest),
                    _ if is_outside => (Answer::One(None), &mut rest),
                    _ if all.methods.is_empty() => (some(), &mut rest),
                    _ => (some(), &mut found),
                };

                // For `Lamp.missing()` the name alone settles it, and rustc would refuse the call.
                let is_common = STANDARD.contains(name);
                if matches!(answer, Answer::One(None)) && !is_common {
                    continue;
                }
                to.push(Question {
                    ty: number,
                    name: name.to_string(),
                    answer,
                });
            }
        }
        counts.micros = start.elapsed().as_micros() / counts.asked.max(1) as u128;
        eprintln!(
            "{} lookups of {} us, {} lead to code for tests",
            counts.asked, counts.micros, counts.in_tests
        );
        slowest.sort_unstable_by(|a, b| b.cmp(a));
        for (time, at, name) in slowest.iter().step_by(slowest.len() / 200 + 1).take(8) {
            eprintln!("  {time:?} ({}).{name}()", types[*at].ty);
        }
        let mut questions = some_of(found, MOST.0);
        questions.extend(some_of(rest, MOST.1));
        Ok(questions)
    })
}

/// The methods that are only there for the tests of the package.
fn in_tests(graph: &ParsedCodeGraph) -> HashSet<MethodNodeId> {
    let of_impls = graph.impls().iter().map(|node| (&node.cfgs, &node.methods));
    let of_traits = graph
        .traits()
        .iter()
        .map(|node| (&node.cfgs, &node.methods));
    let is_test = |cfgs: &[String]| cfgs.iter().any(|cfg| cfg == "test");
    let methods = of_impls.chain(of_traits).flat_map(|(cfgs, methods)| {
        let methods = methods.iter();
        methods.filter(move |method| is_test(cfgs) || is_test(&method.cfgs))
    });
    methods.map(|method| method.id).collect()
}

/// Where each method is. For one that a macro made, the outermost call.
fn methods(
    graph: &ParsedCodeGraph,
    tree: &ModuleTree,
    added: &Added,
) -> HashMap<MethodNodeId, Place> {
    let parents = parents(tree);
    let of_impls = graph
        .impls()
        .iter()
        .map(|node| (AnyNodeId::from(node.id), &node.methods));
    let of_traits = graph
        .traits()
        .iter()
        .map(|node| (AnyNodeId::from(node.id), &node.methods));
    let mut places = HashMap::new();
    for (id, methods) in of_impls.chain(of_traits) {
        let module = parents.get(&id).map(|module| &tree.modules()[module]);
        let Some((file, _)) = module.and_then(|module| place_of(tree, &parents, module)) else {
            continue;
        };
        for method in methods {
            let mut span = method.span;
            let range = loop {
                match span {
                    ItemSpan::Written { place, .. } => break Some(place.range()),
                    ItemSpan::Made { call, .. } => {
                        let mut calls = graph.macro_calls().iter();
                        match calls.find(|node| node.id == call) {
                            Some(call) => span = call.span,
                            None => break None,
                        }
                    }
                }
            };
            if let Some(range) = range {
                let start = added.original(&file, range.start);
                let end = added.original(&file, range.end);
                places.insert(method.id, (file.clone(), start..end));
            }
        }
    }
    places
}

/// The parts of the files that [`write_questions`] added.
struct Added {
    parts: HashMap<PathBuf, Vec<std::ops::Range<usize>>>,
}

impl Added {
    fn new(lines: &HashMap<(PathBuf, usize), usize>) -> Result<Self, XtaskError> {
        let mut by_file: HashMap<PathBuf, BTreeSet<usize>> = HashMap::new();
        for (file, line) in lines.keys() {
            by_file.entry(file.clone()).or_default().insert(*line);
        }
        let mut parts = HashMap::new();
        for (file, lines) in by_file {
            let text = std::fs::read_to_string(&file).map_err(|e| failed(file.display(), e))?;
            // Where each line starts; the first has the number 1.
            let mut starts = vec![0, 0];
            starts.extend(text.match_indices('\n').map(|(at, _)| at + 1));
            let mut added: Vec<std::ops::Range<usize>> = Vec::new();
            for line in lines {
                // Before the first question of a place there are a line break and the line of the helper.
                match added.last_mut() {
                    Some(last) if last.end == starts[line] => last.end = starts[line + 1],
                    _ => added.push(starts[line - 1] - 1..starts[line + 1]),
                }
            }
            parts.insert(file, added);
        }
        Ok(Self { parts })
    }

    /// The place in the file without the questions.
    fn original(&self, file: &Path, byte: usize) -> usize {
        let parts = self.parts.get(file).into_iter().flatten();
        let before = parts.take_while(|part| part.start < byte);
        byte - before.map(|part| part.len()).sum::<usize>()
    }
}
