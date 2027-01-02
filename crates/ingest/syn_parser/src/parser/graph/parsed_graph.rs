#[cfg(feature = "validate")]
use crate::parser::diagnostics::emit_json_diagnostic;
use crate::{
    discovery::{BuildScript, DependencyMap as _, ScriptDoubt, TargetKind},
    error::PartialSuccess,
    parser::diagnostics::{TRACE_TARGET_MERGE, TRACE_TARGET_PRUNE},
    parser::expand::{BUILT_IN, is_unique_name},
    parser::nodes::{AnyTypeId, CallGap, CallOutcome, MacroCall},
    resolve::{
        PruningResult, TreeRelation,
        module_files::{ModuleFiles, ModuleIndex},
        module_tree::{ModuleTree, PathNormalize},
        readings::ReadModules,
        type_resolution_v2::TypeRelationResolver,
        unresolved::GraphIndex,
    },
};
use fxhash::{FxHashMap, FxHashSet};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    ops::Range,
    path::{Path, PathBuf},
};
use tracing::{Level, info, info_span, instrument};

use crate::utils::logging::LOG_TARGET_MOD_TREE_BUILD;

use super::unique;
use super::*;
use ploke_core::PackagePath;
use thiserror::Error; // Add thiserror

#[derive(Error, Debug, Clone, PartialEq)]
pub enum ParsedGraphError {
    #[error("Crate context is missing, cannot determine root path.")]
    MissingCrateContext,
    #[error("Internal error: Expected exactly one crate context, found multiple.")]
    MultipleCrateContexts, // Should not happen with Option, but good practice
    #[error("Root file not found at file path '{0}' in graph.")]
    RootFileNotFound(PathBuf),
    #[error("Duplicate root module file path '{0}' found in graph.")]
    DuplicateRootFile(PathBuf),
}

#[derive(Debug, serde::Serialize, Clone)]
pub struct ParsedCodeGraph {
    /// The absolute path of the file that was parsed.
    pub file_path: PathBuf,
    /// The UUID namespace of the crate this file belongs to.
    pub crate_namespace: Uuid,
    /// The resulting code graph from parsing the file.
    pub graph: CodeGraph,
    /// Crate Context for target crate, such as name, dependencies, etc.
    pub crate_context: Option<CrateContext>,
    /// `cfg` names on items that only the package's build script could decide, if its result is not known. They
    /// count as unset. See [`Self::build_script_problem`].
    pub undecided_cfgs: BTreeSet<String>,
    /// Which `mod` line leads to which reading of a file.
    #[serde(skip)]
    pub(crate) read_modules: ReadModules,
    /// Files that do not parse, with the error. It counts for the targets that use the file.
    #[serde(skip)]
    pub(crate) unparsed_files: BTreeMap<PathBuf, SynParserError>,
    /// Tests, examples and benches that could not be read. What only they use is not in the graph.
    #[serde(skip)]
    pub skipped_targets: Vec<SkippedTarget>,
}

/// A test, example or bench that was left out, or any target with the root file of another
/// ([`SynParserError::SameRoot`]). Any other error in a library or a program is returned instead.
#[derive(Debug, Clone)]
pub struct SkippedTarget {
    pub root: PathBuf,
    pub error: SynParserError,
}

impl SkippedTarget {
    /// The targets of a package that have the root file of another one.
    fn of_same_root(package: &CrateContext) -> impl Iterator<Item = Self> {
        package.same_root.iter().filter_map(|target| {
            let mut read = package.targets.iter();
            let other = read.find(|read| read.root == target.root)?;
            let error = SynParserError::SameRoot {
                kind: target.kind.clone(),
                name: target.name.clone(),
                other_kind: other.kind.clone(),
                other: other.name.clone(),
            };
            let root = target.root.clone();
            Some(Self { root, error })
        })
    }

    /// Whether the file is read, for another target.
    pub fn has_same_root(&self) -> bool {
        matches!(self.error, SynParserError::SameRoot { .. })
    }
}

/// A file that does not parse, and that the library and the programs do not need, as far as is known.
#[derive(Debug, Clone)]
pub struct UnparsedFile {
    pub path: PathBuf,
    pub error: SynParserError,
}

/// The files of one package, each parsed by itself.
#[derive(Debug, Clone, Default)]
pub struct ParsedFiles {
    pub graphs: Vec<ParsedCodeGraph>,
    /// From [`Self::collect`]: neither the library nor a program leads to these.
    pub unparsed: Vec<UnparsedFile>,
}

/// For files that have all been parsed.
impl From<Vec<ParsedCodeGraph>> for ParsedFiles {
    fn from(graphs: Vec<ParsedCodeGraph>) -> Self {
        let unparsed = Vec::new();
        Self { graphs, unparsed }
    }
}

impl ParsedFiles {
    /// Fails if a file does not parse that is not [optional](SynParserError::OptionalFile), or that the `mod` lines of
    /// the library or a program lead to. As in rustc, a file is not part of the package because of its folder: one
    /// that `include!` reads as a value, or a template, stays in [`Self::unparsed`].
    pub fn collect(
        results: Vec<Result<ParsedCodeGraph, SynParserError>>,
    ) -> Result<Self, SynParserError> {
        let mut files = Self::default();
        let mut errors = Vec::new();
        for result in results {
            match result {
                Ok(graph) => files.graphs.push(graph),
                Err(SynParserError::OptionalFile(file)) => files.unparsed.push(*file),
                Err(error) => errors.push(error),
            }
        }
        match files.take_needed() {
            Ok(needed) => errors.extend(needed),
            Err(error) => errors.push(error),
        }
        // Without the root file there is no context, and the error says why.
        if errors.is_empty() {
            files.context()?;
        }
        match (errors.is_empty(), files.graphs.is_empty()) {
            (true, _) => Ok(files),
            (false, true) => Err(SynParserError::MultipleErrors(errors)),
            (false, false) => Err(SynParserError::PartialParsing {
                successes: PartialSuccess(files.graphs),
                errors,
            }),
        }
    }

    /// Takes out the errors of the files that the library or a program leads to.
    fn take_needed(&mut self) -> Result<Vec<SynParserError>, SynParserError> {
        let mut contexts = self
            .graphs
            .iter()
            .filter_map(ParsedCodeGraph::crate_context);
        let (Some(context), false) = (contexts.next(), self.unparsed.is_empty()) else {
            return Ok(Vec::new());
        };
        let paths = self.unparsed.iter().map(|file| file.path.normalize());
        let paths: HashSet<PathBuf> = paths.collect();
        let roots = context.product_roots().collect();
        let needed = ModuleFiles::find_unparsed(&roots, &self.graphs, |path| paths.contains(path))?;
        let unparsed = std::mem::take(&mut self.unparsed).into_iter();
        let (needed, others) = unparsed.partition(|file| needed.contains(&file.path.normalize()));
        self.unparsed = others;
        let needed: Vec<UnparsedFile> = needed;
        Ok(needed.into_iter().map(|file| file.error).collect())
    }

    /// The graphs, if every file parses.
    pub fn all_parsed(self) -> Result<Vec<ParsedCodeGraph>, SynParserError> {
        match self.unparsed.into_iter().next() {
            Some(file) => Err(SynParserError::OptionalFile(Box::new(file))),
            None => Ok(self.graphs),
        }
    }

    /// What discovery found out about the package. The root file of each target has it.
    pub fn context(&self) -> Result<&CrateContext, SynParserError> {
        let mut contexts = self
            .graphs
            .iter()
            .filter_map(ParsedCodeGraph::crate_context);
        match (contexts.next(), self.unparsed.first()) {
            (Some(context), _) => Ok(context),
            (None, Some(file)) => Err(file.error.clone()),
            (None, None) => Err(ParsedGraphError::MissingCrateContext.into()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RootGraphPartition {
    pub root_graphs: Vec<ParsedCodeGraph>,
    pub merged_non_root_graph: Option<ParsedCodeGraph>,
    pub selected_root_paths: Vec<PathBuf>,
}

impl RootGraphPartition {
    pub fn merge_for_root(&self, selected_root: &Path) -> Result<ParsedCodeGraph, SynParserError> {
        let root_graph = self
            .root_graphs
            .iter()
            .find(|graph| graph.file_path == selected_root)
            .cloned()
            .ok_or_else(|| {
                SynParserError::ParsedGraphError(ParsedGraphError::RootFileNotFound(
                    selected_root.to_path_buf(),
                ))
            })?;

        let mut to_merge = vec![root_graph];
        if let Some(non_root) = &self.merged_non_root_graph {
            to_merge.push(non_root.clone());
        }
        ParsedCodeGraph::merge_new(to_merge)
    }
}

fn root_selection_key(path: &Path) -> (u8, PathBuf) {
    let rank = match path.file_name().and_then(|name| name.to_str()) {
        Some("main.rs") => 0,
        Some("lib.rs") => 1,
        _ => 2,
    };
    (rank, path.to_path_buf())
}

/// Where the nodes of one file are in the merged graph of its package.
struct FilePart {
    /// The module of the whole file.
    root: Option<ModuleNodeId>,
    modules: Range<usize>,
    relations: Range<usize>,
    types: Range<usize>,
}

impl FilePart {
    /// The parts of `files`, which are merged in this order.
    fn of_files(files: &[ParsedCodeGraph]) -> Vec<Self> {
        let next = |end: &mut usize, count: usize| {
            let start = *end;
            *end += count;
            start..*end
        };
        let (mut modules, mut relations, mut types) = (0, 0, 0);
        let parts = files.iter().map(|file| {
            let root = file.modules().iter().find(|module| module.is_file_based());
            Self {
                root: root.map(|module| module.id),
                modules: next(&mut modules, file.modules().len()),
                relations: next(&mut relations, file.relations().len()),
                types: next(&mut types, file.type_graph().len()),
            }
        });
        parts.collect()
    }
}

/// The types in files that no tree has. The ID of a type is made from its file, so no other file has them.
fn types_of_files_outside(
    reached: &FxHashSet<ModuleNodeId>,
    parts: &[FilePart],
    types: &[TypeNode],
) -> FxHashSet<AnyTypeId> {
    let outside = parts
        .iter()
        .filter(|part| part.root.is_some_and(|root| !reached.contains(&root)));
    let types = outside.flat_map(|part| &types[part.types.clone()]);
    types.map(|node| node.id()).collect()
}

impl ParsedCodeGraph {
    pub fn new(file_path: PathBuf, crate_namespace: Uuid, graph: CodeGraph) -> Self {
        Self {
            file_path,
            crate_namespace,
            graph,
            crate_context: None,
            undecided_cfgs: BTreeSet::new(),
            read_modules: ReadModules::default(),
            unparsed_files: BTreeMap::new(),
            skipped_targets: Vec::new(),
        }
    }

    /// What the user should know about the build script of the package: that its result is missing and something
    /// needs it, or that it has changed since it ran. With what to do about it.
    pub fn build_script_problem(&self) -> Option<String> {
        let context = self.crate_context.as_ref()?;
        let name = &context.name;
        match context.build_script.as_ref()? {
            BuildScript::Gap(gap) => {
                let calls = self.graph.macro_calls.iter();
                let is_by_script = |call: &&MacroCall| {
                    matches!(call.outcome, CallOutcome::Gap(CallGap::BuildScript(_)))
                };
                let files = calls.filter(is_by_script).count();
                let names = self.undecided_cfgs.iter().map(|name| format!("`{name}`"));
                let names = names.collect::<Vec<_>>().join(", ");
                let missing = match (names.is_empty(), files) {
                    (true, 0) => return None,
                    (false, 0) => format!("These conditions count as not set: {names}"),
                    (true, _) => format!("Files that it writes are missing: {files}"),
                    (false, _) => format!(
                        "These conditions count as not set: {names}. Files that it writes are missing: {files}"
                    ),
                };
                Some(format!("`{name}`: {gap}. {missing}"))
            }
            BuildScript::Ran(run) => match &run.doubt {
                // `Disagrees` is about the features alone, which are read apart.
                Some(
                    doubt @ (ScriptDoubt::ScriptChanged(_)
                    | ScriptDoubt::InputChanged(_)
                    | ScriptDoubt::EnvChanged(_)
                    | ScriptDoubt::ManifestChanged(_)
                    | ScriptDoubt::DependencyChanged(_)
                    | ScriptDoubt::Unread(_)
                    | ScriptDoubt::BuiltWith(_)),
                ) => Some(format!(
                    "`{name}`: {doubt}. What it gave then still counts. `cargo check` runs it again"
                )),
                _ => None,
            },
        }
    }

    /// The files in `src` that do not parse and that no `mod` line of the library or a program leads to. They are not
    /// part of the package, but the user may have thought so.
    pub fn unused_files(&self) -> Vec<UnparsedFile> {
        let context = self.crate_context.as_ref();
        let Some(source) = context.map(|context| context.root_path.join("src").normalize()) else {
            return Vec::new();
        };
        let files = self.unparsed_files.iter();
        let files = files.filter(|(path, _)| path.starts_with(&source));
        files
            .map(|(path, error)| UnparsedFile {
                path: path.clone(),
                error: error.clone(),
            })
            .collect()
    }

    /// Returns a set of dependency names declared in the crate's Cargo.toml.
    ///
    /// Returns an empty set if the crate context (including dependency information)
    /// is not available.
    pub fn dependency_names(&self) -> HashSet<String> {
        self.crate_context
            .as_ref()
            .map(|ctx| {
                // Using the DependencyMap trait's names() method:
                ctx.dependencies()
                    .names()
                    .cloned()
                    .collect::<HashSet<String>>()
                // Alternatively, if accessing the inner map directly:
                // ctx.dependencies.0.keys().cloned().collect::<HashSet<String>>()
            })
            .unwrap_or_default() // Return empty HashSet if crate_context is None
    }

    // TODO: Turn this test back on once we complete the migration to using typed ids.
    /// Whether `name`, as the first part of a path, is a dependency of this package. Tests may also name
    /// those of `[dev-dependencies]`.
    ///
    /// One that no build has counts too, for files that are in no build. Only the names of the libraries that come with
    /// Rust are theirs then.
    pub fn is_dependency(&self, name: &str) -> bool {
        self.is_dependency_for(name, false) || self.is_dependency_for(name, true)
    }

    /// The same for code of the library or a program, or else for code that only a build for tests has. Library code
    /// cannot name one of `[dev-dependencies]`, so `core` is that of Rust there.
    pub(crate) fn is_dependency_for(&self, name: &str, test: bool) -> bool {
        if is_unique_name(name) {
            return true;
        }
        self.crate_context.as_ref().is_some_and(|context| {
            let normal = context.dependencies().inner_map().keys();
            let dev = context.dev_dependencies().inner_map().keys();
            let is_rust = BUILT_IN.contains(&name);
            let is_there = |key: &str| {
                let there = context.builds_with(key);
                match test {
                    true => there.test,
                    false => there.normal,
                }
            };
            normal
                .chain(dev)
                .filter(|key| !is_rust || is_there(key))
                .any(|key| context.name_in_source(key) == name)
        })
    }

    #[instrument(target = TRACE_TARGET_MERGE, skip_all, fields(graph_count = graphs.len()))]
    pub fn partition_by_selected_roots(
        graphs: Vec<Self>,
    ) -> Result<RootGraphPartition, SynParserError> {
        if graphs.is_empty() {
            return Err(SynParserError::MergeRequiresInput);
        }

        let selected_root_paths: FxHashSet<PathBuf> = graphs
            .iter()
            .filter(|graph| graph.crate_context.is_some())
            .map(|graph| graph.file_path.clone())
            .collect();

        if selected_root_paths.is_empty() {
            return Err(SynParserError::ParsedGraphError(
                ParsedGraphError::MissingCrateContext,
            ));
        }

        let mut ordered_selected_roots = selected_root_paths.into_iter().collect_vec();
        ordered_selected_roots.sort();

        let mut root_graphs = Vec::new();
        let mut non_root_graphs = Vec::new();
        for graph in graphs {
            if graph.crate_context.is_some() {
                root_graphs.push(graph);
            } else {
                non_root_graphs.push(graph);
            }
        }

        let merged_non_root_graph = if non_root_graphs.is_empty() {
            None
        } else {
            Some(ParsedCodeGraph::merge_new(non_root_graphs)?)
        };

        Ok(RootGraphPartition {
            root_graphs,
            merged_non_root_graph,
            selected_root_paths: ordered_selected_roots,
        })
    }

    /// Merges every parsed graph in `graphs` by concatenation, without dropping alternate crate
    /// roots. Use this when building a **per-crate union** graph for storage (one namespace, all
    /// target roots), then use per-compilation-unit masks to narrow views.
    ///
    /// Unlike [`Self::merge_new`], this does **not** discard other root graphs when multiple
    /// `CrateContext` roots exist.
    #[instrument(skip_all, fields(graph_count = graphs.len()))]
    pub fn merge_union_all_roots(graphs: Vec<Self>) -> Result<Self, SynParserError> {
        if graphs.is_empty() {
            return Err(SynParserError::MergeRequiresInput);
        }

        let mut graph_iter = graphs.into_iter();
        let mut merged = graph_iter.next().expect("non-empty");
        for g in graph_iter {
            merged.append_all(g)?;
        }

        Ok(merged)
    }

    /// Merges the files of one package and builds a [`ModuleTree`] for each Cargo target root.
    ///
    /// `crate::` means something different in a library and in each binary, so targets are linked
    /// separately. The graph is shared: it keeps every file that at least one target reaches, once.
    #[instrument(target = TRACE_TARGET_MERGE, skip_all, name = "index/parse/merge")]
    pub fn merge_targets(
        files: impl Into<ParsedFiles>,
    ) -> Result<(Self, Vec<ModuleTree>), SynParserError> {
        let files = files.into();
        if files.graphs.is_empty() && files.unparsed.is_empty() {
            return Err(SynParserError::MergeRequiresInput);
        }
        let context = files.context()?;
        // The library and the programs come first: a file that a test shares with them keeps the path
        // that it has there.
        let products: FxHashSet<PathBuf> = context.product_roots().map(Path::to_path_buf).collect();
        let targets = context.targets.iter();
        let mut roots = targets.map(|target| target.root.clone()).collect_vec();
        roots.sort_by_key(|root| (!products.contains(root), root.clone()));

        // A graph with the context comes first, and gives it to the merged graph.
        let mut graphs = files.graphs;
        graphs.sort_by_key(|graph| graph.crate_context.is_none());
        let parts = FilePart::of_files(&graphs);
        // An ID that all files together have once is not twice in some of them.
        let suspects = (!unique::are_unique(&graphs)).then(|| graphs.clone());
        let mut merged = Self::merge_union_all_roots(graphs)?;
        let unparsed = files.unparsed.into_iter();
        merged.unparsed_files = unparsed
            .map(|file| (file.path.normalize(), file.error))
            .collect();

        let mut trees = Vec::with_capacity(roots.len());
        let mut skipped = Vec::new();
        let index = ModuleIndex::new(&merged);
        for root in roots {
            match merged.tree_of_target(&root, &index, &parts, suspects.as_deref()) {
                Ok(tree) => trees.push(tree),
                Err(error) if products.contains(&root) => return Err(error),
                Err(error) => skipped.push(SkippedTarget { root, error }),
            }
        }
        merged.skipped_targets = skipped;
        let reached = trees.iter().flat_map(|tree| tree.modules().keys());
        let reached: FxHashSet<_> = reached.copied().collect();
        let unnamed_types = types_of_files_outside(&reached, &parts, merged.type_graph());
        if trees.is_empty() {
            return Err(merged.skipped_targets.remove(0).error);
        }
        let context = merged.crate_context.as_ref();
        let same_root = context.into_iter().flat_map(SkippedTarget::of_same_root);
        merged.skipped_targets.extend(same_root.collect_vec());
        for SkippedTarget { root, error } in &merged.skipped_targets {
            tracing::warn!("left out the target {}: {error}", root.display());
        }
        for (file, error) in &merged.unparsed_files {
            tracing::warn!("{} is not in the graph: {error}", file.display());
        }

        merged.prune(merged.files_outside(&reached))?;
        let types = &mut merged.graph.type_graph;
        types.retain(|node| !unnamed_types.contains(&node.id()));
        merged.take_module_paths(&trees);
        merged.list_modules_without_file(&trees)?;
        unique::check_unique(&merged)?;

        let index = GraphIndex::new(&merged);
        let library = merged.library_tree(&trees).map(ModuleTree::root);
        match trees.iter().position(|tree| Some(tree.root()) == library) {
            Some(place) => {
                let mut library = trees.remove(place);
                library.link_imports(&index, None)?;
                let resolver = TypeRelationResolver::new(&index, &library, None);
                for tree in &mut trees {
                    tree.link_imports(&index, Some(&resolver))?;
                }
                trees.insert(place, library);
            }
            None => {
                for tree in &mut trees {
                    tree.link_imports(&index, None)?;
                }
            }
        }
        Ok((merged, trees))
    }

    /// Builds the tree of one target from the files that it uses, out of all files of the package. `suspects` are
    /// these files, if one of their IDs is there twice.
    ///
    /// With all files for each target, a package with many tests would take their number times its size.
    fn tree_of_target(
        &self,
        root: &Path,
        index: &ModuleIndex<'_>,
        parts: &[FilePart],
        suspects: Option<&[Self]>,
    ) -> Result<ModuleTree, SynParserError> {
        if let Some(error) = self.unparsed_files.get(&root.normalize()) {
            return Err(error.clone());
        }
        let root_module = index.root(root).ok_or(SynParserError::RootModuleNotFound)?;
        let files = ModuleFiles::find(root_module, index)?;
        let is_used = |part: &FilePart| part.root.is_some_and(|root| files.has(root));
        let used: Vec<_> = parts.iter().filter(|part| is_used(part)).collect();
        let modules = used
            .iter()
            .map(|part| &self.modules()[part.modules.clone()]);
        let relations = used
            .iter()
            .map(|part| &self.relations()[part.relations.clone()]);
        let tree = self.build_tree(root_module, &files, modules.flatten(), relations.flatten())?;
        if let Some(suspects) = suspects {
            let used = suspects.iter().zip(parts).filter(|(_, part)| is_used(part));
            let used = used.map(|(file, _)| file.clone()).collect();
            unique::check_unique(&Self::merge_union_all_roots(used)?)?;
        }
        Ok(tree)
    }

    /// The tree of the package's library, which the other targets can name.
    pub fn library_tree<'a>(&self, trees: &'a [ModuleTree]) -> Option<&'a ModuleTree> {
        let mut targets = self.crate_context.as_ref()?.targets.iter();
        let library = targets.find(|target| target.kind == TargetKind::Lib)?;
        trees.iter().find(|tree| {
            let root = tree.modules().get(&tree.root());
            root.and_then(|module| module.file_path()) == Some(&library.root)
        })
    }

    /// Gives each module the path that its declarations give it. A file that is in several targets
    /// under different paths gets the one of the first target.
    fn take_module_paths(&mut self, trees: &[ModuleTree]) {
        for module in self.modules_mut() {
            let in_tree = trees.iter().find_map(|tree| tree.modules().get(&module.id));
            if let Some(in_tree) = in_tree {
                module.set_path(&in_tree.path);
            }
        }
    }

    /// rustc stops at a `mod name;` that has no file. Here the rest of the package counts, and the module is listed.
    fn list_modules_without_file(&mut self, trees: &[ModuleTree]) -> Result<(), SynParserError> {
        let links = trees.iter().flat_map(|tree| tree.tree_relations());
        let with_file: FxHashSet<_> = links
            .filter_map(|link| match *link.rel() {
                SyntacticRelation::ResolvesToDefinition { source, .. }
                | SyntacticRelation::CustomPath { source, .. } => Some(source),
                _ => None,
            })
            .collect();
        let parents: FxHashMap<_, _> = self
            .relations()
            .iter()
            .filter_map(|relation| match *relation {
                SyntacticRelation::Contains { source, target } => Some((target, source)),
                _ => None,
            })
            .collect();
        let modules: FxHashMap<_, _> = self.modules().iter().map(|node| (node.id, node)).collect();
        let context = self.crate_context.as_ref();
        let package = &context
            .ok_or(ParsedGraphError::MissingCrateContext)?
            .root_path;
        let mut items = Vec::new();
        for module in self.modules() {
            if module.is_file_based() || module.is_inline() || with_file.contains(&module.id) {
                continue;
            }
            let around = |id: ModuleNodeId| parents.get(&id.to_pid()).copied();
            let mut outer = std::iter::successors(around(module.id), |id| around(*id));
            let file = outer.find_map(|id| modules.get(&id)?.file_path());
            let (Some(owner), Some(file)) = (around(module.id), file) else {
                return Err(SynParserError::InternalState(format!(
                    "`mod {};` ({}) is in no file",
                    module.name, module.id
                )));
            };
            items.push(UnreadItem {
                text: format!("mod {} ;", module.name),
                file: PackagePath::new(package, file)?.as_path().to_path_buf(),
                owner: MacroCallOwner::Module(owner),
                span: module.span,
                cfgs: module.cfgs.clone(),
                cause: UnreadCause::NoFile(module.id),
                perhaps_used: None,
            });
        }
        self.graph.unread_items.extend(items);
        Ok(())
    }

    /// Lists the file modules that are not in `reached` and, separately, what is defined in them.
    fn files_outside(&self, reached: &FxHashSet<ModuleNodeId>) -> PruningResult {
        let pruned_module_ids: FxHashSet<ModuleNodeId> = self
            .modules()
            .iter()
            .filter(|module| module.is_file_based())
            .map(|module| module.id)
            .filter(|id| !reached.contains(id))
            .collect();

        let mut children: FxHashMap<AnyNodeId, Vec<AnyNodeId>> = FxHashMap::default();
        for relation in self.relations() {
            children
                .entry(relation.source())
                .or_default()
                .push(relation.target());
        }
        let mut pruned_item_ids: FxHashSet<AnyNodeId> =
            pruned_module_ids.iter().map(|id| id.as_any()).collect();
        let mut queue = pruned_item_ids.iter().copied().collect_vec();
        while let Some(id) = queue.pop() {
            for child in children.get(&id).into_iter().flatten() {
                if pruned_item_ids.insert(*child) {
                    queue.push(*child);
                }
            }
        }

        let pruned_relations = self
            .relations()
            .iter()
            .filter(|relation| {
                pruned_item_ids.contains(&relation.source())
                    || pruned_item_ids.contains(&relation.target())
            })
            .copied()
            .map(TreeRelation::new)
            .collect();
        pruned_item_ids.retain(
            |id| !matches!(id, AnyNodeId::Module(module) if pruned_module_ids.contains(module)),
        );

        PruningResult {
            pruned_module_ids,
            pruned_item_ids,
            pruned_relations,
        }
    }

    /// Merges the files of a single target. Use [`Self::merge_targets`] for a whole package.
    #[instrument(target = TRACE_TARGET_MERGE, skip_all, fields(graph_count = graphs.len()), level = Level::DEBUG)]
    pub fn merge_new(mut graphs: Vec<Self>) -> Result<Self, SynParserError> {
        let roots = graphs
            .iter()
            .filter(|graph| graph.crate_context.is_some())
            .map(|graph| graph.file_path.display())
            .unique_by(|path| path.to_string())
            .collect_vec();
        if roots.len() > 1 {
            return Err(SynParserError::InternalState(format!(
                "merge_new takes the files of one target, but found the roots {}",
                roots.iter().join(", ")
            )));
        }

        let mut new_graph = { graphs.pop().ok_or(SynParserError::MergeRequiresInput)? };

        // Preserve crate context from any graph
        let mut found_context = new_graph.crate_context.take();
        for mut graph in graphs {
            if found_context.is_none() {
                found_context = graph.crate_context.take();
                if let Some(ref ctx) = found_context {
                    tracing::trace!(
                        "name: {}, root_file: {:?}, files: {:#?}",
                        ctx.name,
                        ctx.root_file(),
                        ctx.files
                    );
                } else {
                    tracing::trace!("no crate_context found");
                }
            }
            new_graph.append_all(graph)?;
        }

        new_graph.crate_context = found_context;

        #[cfg(feature = "validate")]
        {
            ParsedCodeGraph::debug_relationships(&new_graph);
            if let Ok(root_file) = new_graph.root_file() {
                tracing::debug!(target: "validate",
                    "{} <- {}",
                    "Validating".log_step(),
                    root_file.display(),
                );
            } else {
                tracing::debug!(target: "validate", "{} <- <no root file>", "Validating".log_step());
            }
            if !new_graph.validate_unique_rels() {
                let _ = emit_json_diagnostic(
                    "merge_new_validate_unique_rels_failed",
                    &json!({
                        "function": "ParsedCodeGraph::merge_new",
                        "file_path": new_graph.file_path.display().to_string(),
                        "graph_node_count": new_graph.node_count(),
                        "relation_count": new_graph.relations().len(),
                    }),
                );
            }
            assert!(new_graph.validate_unique_rels());
        }

        Ok(new_graph)
    }

    // ANCHOR: parsed_graph_append_all
    #[instrument(target = TRACE_TARGET_MERGE, skip_all, fields(left_file = ?self.file_path.as_path(), right_file = ?other.file_path.as_path()))]
    pub fn append_all(&mut self, mut other: Self) -> Result<(), SynParserError> {
        self.graph.append_all(other.graph);
        self.undecided_cfgs.append(&mut other.undecided_cfgs);
        self.read_modules.append(other.read_modules);

        #[cfg(feature = "validate")]
        {
            ParsedCodeGraph::debug_relationships(self);
            log::debug!(target: "validate",
                "{} <- {}",
                "Validating".log_step(),
                self.file_path.as_os_str().to_string_lossy()
            );
            if !self.validate_unique_rels() {
                let _ = emit_json_diagnostic(
                    "append_all_validate_unique_rels_failed",
                    &json!({
                        "function": "ParsedCodeGraph::append_all",
                        "file_path": self.file_path.display().to_string(),
                        "graph_node_count": self.node_count(),
                        "relation_count": self.relations().len(),
                    }),
                );
            }
            assert!(self.validate_unique_rels());
        }

        Ok(())
    }
    // ANCHOR_END: parsed_graph_append_all
    //  We already have the following `Relation`s from parsing that will be useful here:
    //
    // ModuleNode definition---Contains--------------> all primary nodes (NodeId)
    // ModuleNode -------------ModuleImports---------> ImportNode (NodeId)
    // NOTE: all `use` and `pub use` included in ModuleImports, not distinguished by relation
    //
    // The following are necessary to define during module tree construction:
    // (Must be constructed in this order)
    //
    // ModuleNode Delc---------ResolvesToDefinition--> ModuleNode definition
    // ModuleNode decl --------CustomPath------------> module defn for `#[path]` attribute
    // ImportNode--------------ReExport--------------> NodeId of reexported item
    //  Some Notes:
    //  ModuleImports - Note: Some duplication of concerns here, ModuleNode also has field for
    //  `imports` with all the nodes it imports - not just the ids, the full node. I think we were
    //  experimenting with trying to use nested data structures insted of parsing relations.
    //      - Note: Includes both `pub use` and `use` reexports/imports
    //
    //  - The NodeId of the ReExported item might be another re-export.
    // We need a new Relation to represent that connection, but it will be in a different set of
    // logical relations, whereas all of these relations are meant to be syntactically accurate.
    // Changed back to &self as graph is immutable again.
    #[instrument(target = TRACE_TARGET_PRUNE, skip_all, fields(self.file_path = ?self.file_path.as_path()))]
    pub fn build_module_tree(&self) -> Result<(ModuleTree, PruningResult), SynParserError> {
        #[cfg(feature = "validate")]
        {
            if !self.validate_unique_rels() {
                let _ = emit_json_diagnostic(
                    "build_module_tree_validate_unique_rels_failed",
                    &json!({
                        "function": "ParsedCodeGraph::build_module_tree",
                        "file_path": self.file_path.display().to_string(),
                        "graph_node_count": self.node_count(),
                        "relation_count": self.relations().len(),
                    }),
                );
            }
            assert!(self.validate_unique_rels());
        }
        let root_module = match self.get_root_module_checked() {
            Ok(root) => root,
            Err(SynParserError::ParsedGraphError(ParsedGraphError::RootFileNotFound(_))) => {
                self.select_default_root_module()?
            }
            Err(err) => return Err(err),
        };
        self.build_module_tree_from_root_module(root_module)
    }

    #[instrument(target = TRACE_TARGET_PRUNE, skip_all, fields(self.file_path = ?self.file_path.as_path(), root_file = ?root_file))]
    pub fn build_module_tree_for_root_path(
        &self,
        root_file: &Path,
    ) -> Result<(ModuleTree, PruningResult), SynParserError> {
        #[cfg(feature = "validate")]
        {
            if !self.validate_unique_rels() {
                let _ = emit_json_diagnostic(
                    "build_module_tree_for_root_path_validate_unique_rels_failed",
                    &json!({
                        "function": "ParsedCodeGraph::build_module_tree_for_root_path",
                        "file_path": self.file_path.display().to_string(),
                        "root_file": root_file.display().to_string(),
                        "graph_node_count": self.node_count(),
                        "relation_count": self.relations().len(),
                    }),
                );
            }
            assert!(self.validate_unique_rels());
        }
        let root_module = self.root_module_of(root_file)?;
        self.build_module_tree_from_root_module(root_module)
    }

    fn build_module_tree_from_root_module(
        &self,
        root_module: &ModuleNode,
    ) -> Result<(ModuleTree, PruningResult), SynParserError> {
        info!(module_name = root_module.name);
        // 1. Follow the `mod` declarations from the root to the files they stand for.
        let files = ModuleFiles::find(root_module, &ModuleIndex::new(self))?;
        let outside = self.files_outside(&files.reached());

        // 2. Build the tree without what is outside.
        let modules = self.modules().iter();
        let modules = modules.filter(|module| !outside.contains(module.id));
        let pruned = outside.pruned_relations.iter();
        let pruned: FxHashSet<_> = pruned.map(|relation| *relation.rel()).collect();
        let relations = self.relations().iter();
        let relations = relations.filter(|relation| !pruned.contains(relation));
        let tree = self.build_tree(root_module, &files, modules, relations)?;
        Ok((tree, outside))
    }

    /// Builds a tree from the modules and relations of the files that it uses.
    fn build_tree<'a>(
        &self,
        root_module: &ModuleNode,
        files: &ModuleFiles,
        modules: impl Iterator<Item = &'a ModuleNode>,
        relations: impl Iterator<Item = &'a SyntacticRelation>,
    ) -> Result<ModuleTree, SynParserError> {
        // 1. Register the modules under the paths that their declarations give them.
        let context = self.crate_context.as_ref();
        let context = context.ok_or(ParsedGraphError::MissingCrateContext)?;
        let root = root_module.file_path();
        let edition = root.map_or(context.edition, |root| context.edition_of(root));
        let mut tree = ModuleTree::new_from_root(root_module, edition)?;
        for module in modules {
            log_build_tree_processing_module(module);
            let Some(path) = files.path(module.id) else {
                return Err(SynParserError::InternalState(format!(
                    "module `{}` ({}) is in no file and no other module",
                    module.path.join("::"),
                    module.id
                )));
            };
            let mut module = module.clone();
            module.set_path(path);
            tree.add_module(module)?;
        }

        // 2. Copy the relations of these files, and add the links from declarations to files.
        let relations = relations.copied().chain(files.links().iter().copied());
        tree.extend_relations(relations.map_into::<TreeRelation>());
        tree.add_code_blocks(&self.graph.code_blocks);
        Ok(tree)
    }

    /// The module of a root file. The same file as a module of another target does not count.
    fn root_module_of(&self, root_file: &Path) -> Result<&ModuleNode, SynParserError> {
        let has_file = |module: &&ModuleNode| {
            let file = module.file_path();
            file.is_some_and(|file| file.ends_with(root_file))
                && !self.read_modules.is_copy(module.id)
        };
        let mut found = self.modules().iter().filter(has_file);
        match (found.next(), found.next()) {
            (Some(module), None) => Ok(module),
            (Some(module), Some(_)) => Err(SynParserError::DuplicateNode(module.any_id())),
            (None, _) => Err(ParsedGraphError::RootFileNotFound(root_file.to_path_buf()).into()),
        }
    }

    fn select_default_root_module(&self) -> Result<&ModuleNode, SynParserError> {
        self.modules()
            .iter()
            .filter(|module| module.path() == &vec!["crate".to_string()])
            .filter(|module| !self.read_modules.is_copy(module.id))
            .filter_map(|module| module.file_path().map(|path| (module, path)))
            .min_by(|(_, a), (_, b)| root_selection_key(a).cmp(&root_selection_key(b)))
            .map(|(module, _)| module)
            .ok_or(SynParserError::RootModuleNotFound)
    }

    /// Removes every node and relation that belongs to a module that was pruned
    /// from the `ModuleTree`.
    ///
    /// `build_module_tree` returns a
    /// `PruningResult` that lists the module IDs, item IDs and relation IDs that
    /// are no longer part of the tree.
    /// This method uses that list to delete the corresponding data from the
    /// concrete `ParsedCodeGraph` so that the graph and the tree stay in sync.
    ///
    /// **Note:** The current implementation is intentionally simple and may be
    /// optimized later.
    /// **Limitations:**
    /// - Type nodes that are only referenced by the pruned items
    ///   are *not* removed here. `merge_targets` removes them.
    /// - Currently does not explictly verify that secondary node types Variant, Field, Param, and
    ///   GenericParam are removed, though implicitly these are removed since they are fields of
    ///   other primary nodes such as Struct.
    ///
    /// - reviewed by JL Jul 27, 2025
    /// - edited by JL Jul 28, 2025 (added limitation re: secondary nodes)
    #[instrument(target = TRACE_TARGET_PRUNE, skip_all, fields(self.file_path = ?self.file_path.as_path()), level = Level::DEBUG)]
    fn prune(&mut self, pruned_items: PruningResult) -> Result<(), SynParserError> {
        // The types of the unlinked files are dropped in `merge_targets`.
        // NOTE: There are smarter ways of doing the below, this is just the easiest to write. We
        // could also be going through the children of the modules being removed, but I'd rather be
        // inefficient and hamfisted for now. Improve this later.
        //
        // -- handle pruning items
        // Parts of an item, such as fields and methods, go with the item that holds them.
        // ANCHOR: prune_methods_and_retain
        let pruned_item_ids: FxHashSet<AnyNodeId> = pruned_items
            .pruned_item_ids
            .iter()
            .copied()
            .filter(|id| {
                !matches!(id, AnyNodeId::Variant(_))
                    && !matches!(id, AnyNodeId::Field(_))
                    && !matches!(id, AnyNodeId::Param(_))
                    && !matches!(id, AnyNodeId::GenericParam(_))
                    && !matches!(id, AnyNodeId::Method(_))
                    && !matches!(id, AnyNodeId::AssocConst(_))
                    && !matches!(id, AnyNodeId::AssocType(_))
            })
            .chain(pruned_items.pruned_module_ids.iter().map(|id| id.as_any()))
            .collect();

        self.graph.macro_calls.retain(|call| {
            let is_pruned = |ids: &FxHashSet<AnyNodeId>| ids.contains(&call.owner());
            !is_pruned(&pruned_item_ids) && !is_pruned(&pruned_items.pruned_item_ids)
        });
        self.graph
            .foreign_types
            .retain(|node| !pruned_item_ids.contains(&node.owner.into()));
        self.graph
            .unread_items
            .retain(|item| !pruned_item_ids.contains(&item.owner.into()));
        // With the methods, which are not in the list above
        let is_kept = |owner| {
            !pruned_items
                .pruned_item_ids
                .contains(&AnyNodeId::from(owner))
        };
        self.graph.codes.retain(|code| is_kept(code.owner));
        let blocks = &mut self.graph.code_blocks;
        blocks.retain(|block| is_kept(block.key.owner));

        let mut removed = FxHashSet::default();
        let mut keep = |id: AnyNodeId| {
            let pruned = pruned_item_ids.contains(&id);
            if pruned {
                removed.insert(id);
            }
            !pruned
        };
        self.functions_mut().retain(|node| keep(node.any_id()));
        self.defined_types_mut().retain(|node| keep(node.any_id()));
        self.consts_mut().retain(|node| keep(node.any_id()));
        self.statics_mut().retain(|node| keep(node.any_id()));
        self.macros_mut().retain(|node| keep(node.any_id()));
        self.use_statements_mut().retain(|node| keep(node.any_id()));
        self.impls_mut().retain(|node| keep(node.any_id()));
        self.traits_mut().retain(|node| keep(node.any_id()));
        self.modules_mut().retain(|node| keep(node.any_id()));
        // ANCHOR_END: prune_methods_and_retain
        if let Some(missing) = pruned_item_ids.difference(&removed).next() {
            return Err(SynParserError::InternalState(format!(
                "{} of {} items to prune are not in the graph, such as {missing}",
                pruned_item_ids.len() - removed.len(),
                pruned_item_ids.len(),
            )));
        }

        // -- handle pruning relations
        // Links that only the tree has, such as `ResolvesToDefinition`, are not in the graph.
        let pruned_relations: FxHashSet<_> = pruned_items
            .pruned_relations
            .iter()
            .map(|relation| *relation.rel())
            .collect();
        self.relations_mut()
            .retain(|relation| !pruned_relations.contains(relation));
        Ok(())
    }

    /// Builds the complete module-tree for this crate and prunes all items that
    /// belong to file-based modules that could not be linked to the tree.
    ///
    /// This is the primary public-facing API for turning the flat set of parsed
    /// files into a coherent crate-level structure:
    ///
    /// 1. Constructs a `ModuleTree` from the root module.
    /// 2. Registers every `ModuleNode` (definitions and declarations).
    /// 3. Copies all syntactic relations into the tree.
    /// 4. Establishes inter-module links (`ResolvesToDefinition`,
    ///    `CustomPath`, …).
    /// 5. Prunes file-based modules that remain unlinked after the above steps.
    /// 6. Removes every node, module and relation listed in the `PruningResult`
    ///    from the current `ParsedCodeGraph`, keeping the graph and the tree
    ///    consistent.
    ///
    /// After a successful call the `ParsedCodeGraph` contains only items that are
    /// reachable through the resulting `ModuleTree`.
    ///
    /// # Errors
    /// Returns any error encountered during tree construction, path resolution,
    /// or pruning (in creating the items to prune within build_module_tree).
    /// - JL Reviewed, Jul 28, 2025
    #[instrument(target = TRACE_TARGET_PRUNE, skip(self), fields(pruned_relations, pruned_modules, pruned_items))]
    pub fn build_tree_and_prune(&mut self) -> Result<ModuleTree, ploke_error::Error> {
        let (mut tree, pruned_items) = {
            let _span = info_span!("build_module_tree").entered();
            self.build_module_tree()?
        };
        {
            let _span = info_span!(
                "prune_graph_from_tree",
                pruned_modules = pruned_items.pruned_module_ids.len(),
                pruned_items = pruned_items.pruned_item_ids.len(),
                pruned_relations = pruned_items.pruned_relations.len()
            )
            .entered();
            self.prune(pruned_items)?;
        }
        self.take_module_paths(std::slice::from_ref(&tree));
        unique::check_unique(self)?;
        tree.link_imports(&GraphIndex::new(self), None)?;
        Ok(tree)
    }

    #[instrument(target = TRACE_TARGET_PRUNE, skip(self), fields(pruned_relations, pruned_modules, pruned_items, root_file = ?root_file))]
    pub fn build_tree_and_prune_for_root_path(
        &mut self,
        root_file: &Path,
    ) -> Result<ModuleTree, ploke_error::Error> {
        let (mut tree, pruned_items) = {
            let _span = info_span!("build_module_tree_for_root").entered();
            self.build_module_tree_for_root_path(root_file)?
        };
        {
            let _span = info_span!(
                "prune_graph_from_tree",
                pruned_modules = pruned_items.pruned_module_ids.len(),
                pruned_items = pruned_items.pruned_item_ids.len(),
                pruned_relations = pruned_items.pruned_relations.len()
            )
            .entered();
            self.prune(pruned_items)?;
        }
        self.take_module_paths(std::slice::from_ref(&tree));
        unique::check_unique(self)?;
        tree.link_imports(&GraphIndex::new(self), None)?;
        Ok(tree)
    }

    pub fn crate_context(&self) -> Option<&CrateContext> {
        self.crate_context.as_ref()
    }

    pub fn node_count(&self) -> usize {
        self.graph.functions.len()
            + self.graph.defined_types.len()
            + self.graph.type_graph.len()
            + self.graph.impls.len()
            + self.graph.traits.len()
            + self.graph.modules.len()
            + self.graph.consts.len()
            + self.graph.statics.len()
            + self.graph.macros.len()
            + self.graph.use_statements.len()
    }

    pub fn root_file(&self) -> Result<&Path, SynParserError> {
        let context = self
            .crate_context
            .as_ref() // Borrow the context
            .ok_or(ParsedGraphError::MissingCrateContext)?;
        let root_path = context
            .root_file()
            .ok_or_else(|| ParsedGraphError::RootFileNotFound(context.root_path.clone()))?;
        Ok(root_path)
    }

    pub fn get_root_module_checked(&self) -> Result<&ModuleNode, SynParserError> {
        // Ensure crate_context exists
        // eprintln!("crate_context: {:#?}", self.crate_context);
        // NOTE: Crate context not available for individual nodes.
        let context = self
            .crate_context
            .as_ref() // Borrow the context
            .ok_or(ParsedGraphError::MissingCrateContext)?;

        // Get the root path from the context
        let root_path = context
            .root_file()
            .ok_or_else(|| ParsedGraphError::RootFileNotFound(context.root_path.clone()))?;

        // Find the module by its file path.
        self.root_module_of(root_path)
    }
}

impl GraphAccess for ParsedCodeGraph {
    fn functions(&self) -> &[FunctionNode] {
        &self.graph.functions
    }

    fn defined_types(&self) -> &[TypeDefNode] {
        &self.graph.defined_types
    }

    fn type_graph(&self) -> &[TypeNode] {
        &self.graph.type_graph
    }

    fn impls(&self) -> &[ImplNode] {
        &self.graph.impls
    }

    fn traits(&self) -> &[TraitNode] {
        &self.graph.traits
    }

    fn relations(&self) -> &[SyntacticRelation] {
        // Updated type
        &self.graph.relations
    }

    fn modules(&self) -> &[ModuleNode] {
        &self.graph.modules
    }

    // Removed values()
    fn consts(&self) -> &[ConstNode] {
        // Added
        &self.graph.consts
    }

    fn statics(&self) -> &[StaticNode] {
        // Added
        &self.graph.statics
    }

    fn macros(&self) -> &[MacroNode] {
        &self.graph.macros
    }

    fn use_statements(&self) -> &[ImportNode] {
        &self.graph.use_statements
    }

    fn functions_mut(&mut self) -> &mut Vec<FunctionNode> {
        &mut self.graph.functions
    }

    fn defined_types_mut(&mut self) -> &mut Vec<TypeDefNode> {
        &mut self.graph.defined_types
    }

    fn type_graph_mut(&mut self) -> &mut Vec<TypeNode> {
        &mut self.graph.type_graph
    }

    fn impls_mut(&mut self) -> &mut Vec<ImplNode> {
        &mut self.graph.impls
    }

    fn traits_mut(&mut self) -> &mut Vec<TraitNode> {
        &mut self.graph.traits
    }

    fn relations_mut(&mut self) -> &mut Vec<SyntacticRelation> {
        // Updated type
        &mut self.graph.relations
    }

    fn modules_mut(&mut self) -> &mut Vec<ModuleNode> {
        &mut self.graph.modules
    }

    // Removed values_mut()
    fn consts_mut(&mut self) -> &mut Vec<ConstNode> {
        // Added
        &mut self.graph.consts
    }

    fn statics_mut(&mut self) -> &mut Vec<StaticNode> {
        // Added
        &mut self.graph.statics
    }

    fn macros_mut(&mut self) -> &mut Vec<MacroNode> {
        &mut self.graph.macros
    }

    fn use_statements_mut(&mut self) -> &mut Vec<ImportNode> {
        &mut self.graph.use_statements
    }

    fn macro_calls(&self) -> &[MacroCall] {
        &self.graph.macro_calls
    }

    fn foreign_types(&self) -> &[ForeignType] {
        &self.graph.foreign_types
    }

    fn unread_items(&self) -> &[UnreadItem] {
        &self.graph.unread_items
    }

    // Removed prune_items method to keep ParsedCodeGraph immutable for now.
}

/// Logs the start of processing a module during module tree building.
fn log_build_tree_processing_module(module: &ModuleNode) {
    debug!(target: LOG_TARGET_MOD_TREE_BUILD, "{} {} ({}) | Visibility: {}",
        "Processing module for tree:".log_header(),
        module.name.log_name(),
        module.id.to_string().magenta(),
        format!("{:?}", module.visibility).cyan()
    );
}

#[cfg(test)]
mod tests {
    use anyhow::{Ok, Result};
    use tempfile::tempdir;

    use crate::utils::test_setup::run_phases_and_collect;
    use crate::{discovery::run_discovery_phase, parser::analyze_files_parallel};

    use super::*;

    #[test]
    fn test_build_mod_tree() -> Result<()> {
        let _ = env_logger::builder()
            .format_file(true)
            .format_line_number(true)
            .is_test(true)
            .format_timestamp(None) // Disable timestamps
            .try_init();
        let parsed_graphs = run_phases_and_collect("file_dir_detection");

        let merged = ParsedCodeGraph::merge_new(parsed_graphs)?;
        merged.build_module_tree()?;
        Ok(())
    }

    #[test]
    fn test_build_mod_tree_inners() -> Result<()> {
        let _ = env_logger::builder()
            .is_test(true)
            .format_timestamp(None) // Disable timestamps
            .try_init();
        let parsed_graphs = run_phases_and_collect("file_dir_detection");

        let merged = ParsedCodeGraph::merge_new(parsed_graphs)?;
        #[cfg(feature = "validate")]
        assert!(merged.validate_unique_rels());
        let (tree, outside) = merged.build_module_tree()?;
        for module in merged.modules() {
            assert_ne!(
                tree.modules().contains_key(&module.id),
                outside.contains(module.id),
                "a module is in the tree or outside it"
            );
            if outside.contains(module.id) {
                continue;
            }

            // Check all imports make it in as well:
            for import in &module.imports {
                let import_is_in_tree = tree
                    .pending_imports()
                    .iter()
                    .map(|pi| pi.import_node().import_id())
                    .find(|pending_import_id| *pending_import_id == import.id);

                let export_is_in_tree = tree
                    .pending_exports()
                    .iter()
                    .map(|pi| pi.export_node().import_id())
                    .find(|pending_export_id| *pending_export_id == import.id);
                // Note the use of the exclusive or `^` symbol
                assert!(
                    import_is_in_tree.is_some() ^ export_is_in_tree.is_some(),
                    "Expect imports to be sorted into either imports or exports in the tree, not both, not neither."
                );
            }
        }

        Ok(())
    }

    #[test]
    fn partition_by_selected_roots_keeps_root_and_non_root_graphs_separate() {
        let tmp = tempdir().unwrap();
        let crate_root = tmp.path().join("split_roots_pkg");
        std::fs::create_dir_all(crate_root.join("src")).unwrap();
        std::fs::write(
            crate_root.join("Cargo.toml"),
            r#"[package]
name = "split_roots_pkg"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();
        std::fs::write(crate_root.join("src/lib.rs"), "pub mod shared;\n").unwrap();
        std::fs::write(
            crate_root.join("src/main.rs"),
            "mod shared;\nfn main() {}\n",
        )
        .unwrap();
        std::fs::write(crate_root.join("src/shared.rs"), "pub fn ping() {}\n").unwrap();

        let discovery = run_discovery_phase(None, std::slice::from_ref(&crate_root)).unwrap();
        let parsed = analyze_files_parallel(&discovery, 0)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();

        let partition = ParsedCodeGraph::partition_by_selected_roots(parsed).unwrap();

        assert_eq!(partition.root_graphs.len(), 2);
        assert_eq!(partition.selected_root_paths.len(), 2);
        assert!(
            partition
                .selected_root_paths
                .iter()
                .any(|p| p.ends_with("src/main.rs"))
        );
        assert!(
            partition
                .selected_root_paths
                .iter()
                .any(|p| p.ends_with("src/lib.rs"))
        );
        assert!(partition.merged_non_root_graph.is_some());
    }

    #[test]
    fn peeled_root_builds_tree_without_duplicate_crate_roots() {
        let tmp = tempdir().unwrap();
        let crate_root = tmp.path().join("peeled_root_pkg");
        std::fs::create_dir_all(crate_root.join("src")).unwrap();
        std::fs::write(
            crate_root.join("Cargo.toml"),
            r#"[package]
name = "peeled_root_pkg"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();
        std::fs::write(crate_root.join("src/lib.rs"), "pub mod shared;\n").unwrap();
        std::fs::write(
            crate_root.join("src/main.rs"),
            "mod shared;\nfn main() {}\n",
        )
        .unwrap();
        std::fs::write(crate_root.join("src/shared.rs"), "pub fn ping() {}\n").unwrap();

        let discovery = run_discovery_phase(None, std::slice::from_ref(&crate_root)).unwrap();
        let parsed = analyze_files_parallel(&discovery, 0)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let partition = ParsedCodeGraph::partition_by_selected_roots(parsed).unwrap();
        let selected_root = crate_root.join("src/main.rs");

        let mut merged = partition.merge_for_root(&selected_root).unwrap();
        merged
            .build_tree_and_prune_for_root_path(&selected_root)
            .unwrap();

        let crate_root_modules = merged
            .modules()
            .iter()
            .filter(|module| module.path() == &vec!["crate".to_string()])
            .collect_vec();
        assert_eq!(crate_root_modules.len(), 1);
        assert_eq!(
            crate_root_modules[0]
                .file_path()
                .expect("crate root should be file-based"),
            &selected_root
        );
    }
}
