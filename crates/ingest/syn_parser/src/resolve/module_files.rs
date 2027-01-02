//! Finds the file of each `mod name;`, starting at the root file of a target.
//!
//! Files are parsed in parallel, so a file's own module path is a guess from its place on disk
//! (ADR-005). The real path depends on the declarations that lead to the file. This follows
//! `mod_file_path` in rustc's `rustc_expand::module`.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use fxhash::{FxHashMap, FxHashSet};

use super::{ModuleTreeError, module_tree::PathNormalize, readings::Reading};
use crate::parser::{
    ParsedCodeGraph,
    graph::{CodeGraph, GraphAccess},
    nodes::{
        AsAnyNodeId, MacroCall, MacroCallNodeId, ModuleNode, ModuleNodeId, NodePath,
        extract_path_attr_from_node,
    },
    relations::SyntacticRelation,
};

/// The modules that a target reaches from its root file.
#[derive(Debug, Default)]
pub(crate) struct ModuleFiles {
    /// Files that do not parse.
    unparsed: BTreeSet<PathBuf>,
    /// The path of each module by its declarations, from the root down.
    paths: FxHashMap<ModuleNodeId, Vec<String>>,
    /// From each `mod name;` to its file.
    links: Vec<SyntacticRelation>,
}

/// Where the files of the modules declared in a module are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    dir: PathBuf,
    /// `a` for the file `a.rs`: `mod b;` in it is `a/b.rs`, but a `#[path]` starts at `dir`.
    folder: Option<String>,
    /// The `include!` whose file this is, or is in.
    include: Option<MacroCallNodeId>,
}

impl Place {
    pub(crate) fn of_file(file: &Path, folder: Option<String>) -> Result<Self, ModuleTreeError> {
        let dir = file
            .parent()
            .ok_or_else(|| ModuleTreeError::FilePathMissingParent(file.to_path_buf()))?;
        Ok(Self {
            dir: dir.to_path_buf(),
            folder,
            include: None,
        })
    }

    /// The place that counts for `module`, which is declared here. In a file that `include!` brings, rustc looks
    /// beside that file, as if it were a `mod.rs`.
    pub(crate) fn for_module<'a>(
        &self,
        module: &ModuleNode,
        call_of: impl Fn(MacroCallNodeId) -> Option<&'a MacroCall>,
    ) -> Result<Self, ModuleTreeError> {
        let call = module.span.call().and_then(&call_of);
        let mut around = std::iter::successors(call, |call| call.outer.and_then(&call_of));
        match around.find_map(|call| Some((call.id, &call.included.as_ref()?.path))) {
            Some((id, file)) if self.include != Some(id) => Ok(Self {
                include: Some(id),
                ..Self::of_file(file, None)?
            }),
            _ => Ok(self.clone()),
        }
    }

    fn inside(&self) -> PathBuf {
        match &self.folder {
            Some(folder) => self.dir.join(folder),
            None => self.dir.clone(),
        }
    }

    /// Where the files of the modules declared in `mod name { .. }` are.
    pub(crate) fn of_inline(&self, module: &ModuleNode) -> Self {
        self.of_inline_named(&module.name, extract_path_attr_from_node(module))
    }

    /// The same by the name and the `#[path]` alone, for who has no node.
    pub(crate) fn of_inline_named(&self, name: &str, path: Option<&str>) -> Self {
        let dir = match path {
            Some(attr) => self.dir.join(attr),
            None => self.inside().join(file_stem(name)),
        };
        Self {
            dir,
            folder: None,
            include: self.include,
        }
    }

    /// The files that `mod name;` can stand for, each with the place of the modules declared in it: the
    /// one of its `#[path]`, or else `name.rs` and `name/mod.rs`.
    pub(crate) fn files_of(
        &self,
        module: &ModuleNode,
    ) -> Result<Vec<(PathBuf, Self)>, ModuleTreeError> {
        self.files_named(&module.name, extract_path_attr_from_node(module))
    }

    /// The same by the name and the `#[path]` alone, for who has no node.
    pub(crate) fn files_named(
        &self,
        name: &str,
        path: Option<&str>,
    ) -> Result<Vec<(PathBuf, Self)>, ModuleTreeError> {
        if let Some(attr) = path {
            let file = self.dir.join(attr).normalize();
            let place = Self::of_file(&file, None)?;
            return Ok(vec![(file, place)]);
        }
        let stem = file_stem(name);
        let beside = self.inside().join(format!("{stem}.rs")).normalize();
        let within = self.inside().join(stem).join("mod.rs").normalize();
        let of_beside = Self::of_file(&beside, Some(stem.to_string()))?;
        let of_within = Self::of_file(&within, None)?;
        Ok(vec![(beside, of_beside), (within, of_within)])
    }
}

fn file_stem(name: &str) -> &str {
    name.trim_start_matches("r#")
}

type Children<'a> = FxHashMap<ModuleNodeId, Vec<&'a ModuleNode>>;

fn children_of(graph: &impl GraphAccess) -> Children<'_> {
    let modules = graph.modules().iter();
    let by_id: FxHashMap<_, _> = modules.map(|module| (module.id, module)).collect();
    let mut children: FxHashMap<_, Vec<_>> = FxHashMap::default();
    for relation in graph.relations() {
        if let SyntacticRelation::Contains { source, target } = relation
            && let Ok(target) = ModuleNodeId::try_from(*target)
            && let Some(child) = by_id.get(&target)
        {
            children.entry(*source).or_default().push(*child);
        }
    }
    children
}

/// The files that the `mod name;` lines of one parsed file can stand for, whether they exist or not.
///
/// How the file itself is declared decides whether its modules are beside it or in a folder with its name.
/// That is not known here, so both count.
pub(crate) fn declared_files(file: &CodeGraph) -> Result<Vec<PathBuf>, ModuleTreeError> {
    let children = children_of(file);
    let Some(root) = file.modules().iter().find(|module| module.is_file_based()) else {
        return Ok(Vec::new());
    };
    let path = root.file_path();
    let path = path.ok_or(ModuleTreeError::RootModuleNotFileBased(root.id))?;
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned());
    let mut open = vec![
        (root.id, Place::of_file(path, None)?),
        (root.id, Place::of_file(path, stem)?),
    ];
    let call_of = |id| file.macro_calls().iter().find(|call| call.id == id);
    let mut files = Vec::new();
    while let Some((parent, place)) = open.pop() {
        for child in children.get(&parent).into_iter().flatten() {
            let place = place.for_module(child, call_of)?;
            if child.is_inline() {
                open.push((child.id, place.of_inline(child)));
            } else {
                files.extend(place.files_of(child)?.into_iter().map(|(file, _)| file));
            }
        }
    }
    Ok(files)
}

/// The modules of some files by file and by the module around them. One serves all targets of a package.
pub(crate) struct ModuleIndex<'a> {
    files: Vec<&'a ParsedCodeGraph>,
    /// Without the further readings of a file, see [`super::readings`].
    by_file: FxHashMap<PathBuf, &'a ModuleNode>,
    by_line: FxHashMap<ModuleNodeId, &'a Reading>,
    by_id: FxHashMap<ModuleNodeId, &'a ModuleNode>,
    children: Children<'a>,
    /// Made when the first module that a macro made is met: few packages have one.
    calls: OnceCell<FxHashMap<MacroCallNodeId, &'a MacroCall>>,
}

impl<'a> ModuleIndex<'a> {
    pub(crate) fn new(graph: &'a ParsedCodeGraph) -> Self {
        Self::of_files([graph])
    }

    /// `files`: a merged graph, or files that are not merged yet.
    fn of_files(files: impl IntoIterator<Item = &'a ParsedCodeGraph>) -> Self {
        let files: Vec<_> = files.into_iter().collect();
        let (mut by_file, mut by_id) = (FxHashMap::default(), FxHashMap::default());
        for file in &files {
            for module in file.modules() {
                if let Some(path) = module.file_path() {
                    by_id.insert(module.id, module);
                    if !file.read_modules.is_copy(module.id) {
                        by_file.insert(path.normalize(), module);
                    }
                }
            }
        }
        let lines = files.iter().flat_map(|file| file.read_modules.lines());
        Self {
            by_line: lines.collect(),
            by_file,
            by_id,
            // A link between a module and one in it does not leave the file.
            children: files.iter().flat_map(|file| children_of(*file)).collect(),
            calls: OnceCell::new(),
            files,
        }
    }

    /// The module of a file that is the root of a target.
    pub(crate) fn root(&self, path: &Path) -> Option<&'a ModuleNode> {
        self.by_file.get(&path.normalize()).copied()
    }

    /// The module of the file that a `mod` line leads to. Files that were not parsed together do not say to which line
    /// they belong.
    fn module_of(&self, line: ModuleNodeId, path: &Path) -> Option<&'a ModuleNode> {
        let first = self.by_file.get(path).copied()?;
        match self.by_line.get(&line) {
            Some(Reading::Module(module)) => self.by_id.get(module).copied(),
            _ => Some(first),
        }
    }

    fn call(&self, id: MacroCallNodeId) -> Option<&'a MacroCall> {
        let calls = self.calls.get_or_init(|| {
            let calls = self.files.iter().flat_map(|file| file.macro_calls());
            calls.map(|call| (call.id, call)).collect()
        });
        calls.get(&id).copied()
    }
}

impl ModuleFiles {
    /// Fails if the root leads to a file that does not parse.
    pub(crate) fn find(
        root: &ModuleNode,
        index: &ModuleIndex<'_>,
    ) -> Result<Self, ModuleTreeError> {
        let unparsed_in = |path: &Path| {
            let mut files = index.files.iter();
            files.find_map(|file| file.unparsed_files.get(path))
        };
        let found = Self::walk(root, index, |path| unparsed_in(path).is_some())?;
        match found.unparsed.first().and_then(|path| unparsed_in(path)) {
            Some(error) => Err(ModuleTreeError::SynParserError(Box::new(error.clone()))),
            None => Ok(found),
        }
    }

    /// The files that do not parse and that one of the roots leads to. `is_unparsed`: for a path without `..`.
    pub(crate) fn find_unparsed(
        roots: &HashSet<&Path>,
        files: &[ParsedCodeGraph],
        is_unparsed: impl Fn(&Path) -> bool,
    ) -> Result<BTreeSet<PathBuf>, ModuleTreeError> {
        let index = ModuleIndex::of_files(files);
        let mut found = BTreeSet::new();
        for root in roots {
            // A root that does not parse is an error of its own.
            if let Some(root) = index.by_file.get(&root.normalize()) {
                found.extend(Self::walk(root, &index, &is_unparsed)?.unparsed);
            }
        }
        Ok(found)
    }

    fn walk(
        root: &ModuleNode,
        index: &ModuleIndex<'_>,
        is_unparsed: impl Fn(&Path) -> bool,
    ) -> Result<Self, ModuleTreeError> {
        let children = &index.children;
        let root_file = &root
            .file_path()
            .ok_or(ModuleTreeError::RootModuleNotFileBased(root.id))?
            .normalize();
        let mut found = Self::default();
        // Also for a program such as `src/bin/tool.rs`: in its code, `crate` is that file.
        found.paths.insert(root.id, vec!["crate".to_string()]);
        let mut queue = VecDeque::from([(root.id, Place::of_file(root_file, None)?)]);
        while let Some((parent, place)) = queue.pop_front() {
            for child in children.get(&parent).into_iter().flatten() {
                let place = place.for_module(child, |id| index.call(id))?;
                let mut path = found.paths[&parent].clone();
                path.push(child.name.clone());
                found.paths.insert(child.id, path.clone());

                if child.is_inline() {
                    queue.push_back((child.id, place.of_inline(child)));
                    continue;
                }

                match index.by_line.get(&child.id) {
                    Some(Reading::Unparsed(error)) => {
                        return Err(ModuleTreeError::SynParserError(error.clone()));
                    }
                    // `ParsedCodeGraph::merge_targets` lists it.
                    Some(Reading::Circle) => continue,
                    Some(Reading::Module(_)) | None => {}
                }
                let attr = extract_path_attr_from_node(*child);
                let mut file = None;
                for (candidate, place) in place.files_of(child)? {
                    if is_unparsed(&candidate) {
                        found.unparsed.insert(candidate);
                        continue;
                    }
                    match (index.module_of(child.id, &candidate), file.take()) {
                        (Some(second), Some((first, _))) => {
                            let first: &ModuleNode = first;
                            return Err(ModuleTreeError::DuplicatePath {
                                path: NodePath::try_from(path)?,
                                existing_id: first.id.as_any(),
                                conflicting_id: second.id.as_any(),
                            });
                        }
                        (Some(found), None) => file = Some((found, place)),
                        (None, _) if attr.is_some() => {
                            missing_path_attr(child, &candidate, root_file)?;
                        }
                        (None, found) => file = found,
                    }
                }
                let Some((file, place)) = file else {
                    // `ParsedCodeGraph::merge_targets` lists it.
                    continue;
                };
                found.links.push(match attr {
                    Some(_) => SyntacticRelation::CustomPath {
                        source: child.id,
                        target: file.id,
                    },
                    None => SyntacticRelation::ResolvesToDefinition {
                        source: child.id,
                        target: file.id,
                    },
                });
                // Files that were parsed together have a module for each line.
                if !found.paths.contains_key(&file.id) {
                    found.paths.insert(file.id, path);
                    queue.push_back((file.id, place));
                } else {
                    tracing::warn!(
                        "`mod {};` at `{}` leads to a file that is already the module `{}`; its own `mod` lines are followed only from there",
                        child.name,
                        path.join("::"),
                        found.paths[&file.id].join("::")
                    );
                }
            }
        }
        Ok(found)
    }

    pub(crate) fn path(&self, module: ModuleNodeId) -> Option<&[String]> {
        self.paths.get(&module).map(Vec::as_slice)
    }

    pub(crate) fn links(&self) -> &[SyntacticRelation] {
        &self.links
    }

    pub(crate) fn has(&self, module: ModuleNodeId) -> bool {
        self.paths.contains_key(&module)
    }

    pub(crate) fn reached(&self) -> FxHashSet<ModuleNodeId> {
        self.paths.keys().copied().collect()
    }
}

/// Files outside the package are not read, and published packages can lack those outside the folder of the
/// root file, so only a file inside that folder must exist.
fn missing_path_attr(
    module: &ModuleNode,
    file: &Path,
    root_file: &Path,
) -> Result<(), ModuleTreeError> {
    if root_file
        .parent()
        .is_some_and(|source| file.starts_with(source))
    {
        return Err(ModuleTreeError::ModuleKindinitionNotFound(format!(
            "`{}` of `mod {};` ({})",
            file.display(),
            module.name,
            module.id
        )));
    }
    Ok(())
}
