//! Finds the file of each `mod name;`, starting at the root file of a target.
//!
//! Files are parsed in parallel, so a file's own module path is a guess from its place on disk
//! (ADR-005). The real path depends on the declarations that lead to the file. This follows
//! `mod_file_path` in rustc's `rustc_expand::module`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use super::{ModuleTreeError, module_tree::PathNormalize};
use crate::parser::{
    ParsedCodeGraph,
    graph::GraphAccess,
    nodes::{AsAnyNodeId, ModuleNode, ModuleNodeId, NodePath, extract_path_attr_from_node},
    relations::SyntacticRelation,
};

/// The modules that a target reaches from its root file.
#[derive(Debug, Default)]
pub(crate) struct ModuleFiles {
    /// The path of each module by its declarations, from the root down.
    paths: HashMap<ModuleNodeId, Vec<String>>,
    /// From each `mod name;` to its file.
    links: Vec<SyntacticRelation>,
}

/// Where the files of the modules declared in a module are.
#[derive(Clone)]
struct Place {
    dir: PathBuf,
    /// `a` for the file `a.rs`: `mod b;` in it is `a/b.rs`, but a `#[path]` starts at `dir`.
    folder: Option<String>,
}

impl Place {
    fn of_file(file: &Path, folder: Option<String>) -> Result<Self, ModuleTreeError> {
        let dir = file
            .parent()
            .ok_or_else(|| ModuleTreeError::FilePathMissingParent(file.to_path_buf()))?;
        Ok(Self {
            dir: dir.to_path_buf(),
            folder,
        })
    }

    fn inside(&self) -> PathBuf {
        match &self.folder {
            Some(folder) => self.dir.join(folder),
            None => self.dir.clone(),
        }
    }
}

impl ModuleFiles {
    pub(crate) fn find(
        root: &ModuleNode,
        graph: &ParsedCodeGraph,
    ) -> Result<Self, ModuleTreeError> {
        let modules = graph.modules();
        let by_id: HashMap<ModuleNodeId, &ModuleNode> =
            modules.iter().map(|module| (module.id, module)).collect();
        let by_file: HashMap<PathBuf, &ModuleNode> = modules
            .iter()
            .filter_map(|module| Some((module.file_path()?.normalize(), module)))
            .collect();
        let mut children: HashMap<ModuleNodeId, Vec<&ModuleNode>> = HashMap::new();
        for relation in graph.relations() {
            if let SyntacticRelation::Contains { source, target } = relation
                && let Ok(target) = ModuleNodeId::try_from(*target)
                && let Some(child) = by_id.get(&target)
            {
                children.entry(*source).or_default().push(child);
            }
        }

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
                let mut path = found.paths[&parent].clone();
                path.push(child.name.clone());
                found.paths.insert(child.id, path.clone());

                let attr = extract_path_attr_from_node(*child);
                let file_stem = child.name.trim_start_matches("r#");
                if child.is_inline() {
                    let dir = match attr {
                        Some(attr) => place.dir.join(attr),
                        None => place.inside().join(file_stem),
                    };
                    queue.push_back((child.id, Place { dir, folder: None }));
                    continue;
                }

                let (file, place) = match attr {
                    Some(attr) => {
                        let path = place.dir.join(attr).normalize();
                        check_parsed(graph, &path)?;
                        let file = by_file.get(path.as_path()).copied();
                        if file.is_none() {
                            missing_path_attr(child, &path, root_file)?;
                        }
                        (file, Place::of_file(&path, None)?)
                    }
                    None => {
                        let beside = place.inside().join(format!("{file_stem}.rs")).normalize();
                        let within = place.inside().join(file_stem).join("mod.rs").normalize();
                        check_parsed(graph, &beside)?;
                        check_parsed(graph, &within)?;
                        let found = (by_file.get(&*beside), by_file.get(&*within));
                        match found {
                            (Some(first), Some(second)) => {
                                return Err(ModuleTreeError::DuplicatePath {
                                    path: NodePath::try_from(path)?,
                                    existing_id: first.id.as_any(),
                                    conflicting_id: second.id.as_any(),
                                });
                            }
                            (None, file) => (file.copied(), Place::of_file(&within, None)?),
                            (file, None) => (
                                file.copied(),
                                Place::of_file(&beside, Some(file_stem.to_string()))?,
                            ),
                        }
                    }
                };
                let Some(file) = file else {
                    tracing::warn!("no file for `mod {};` in `{}`", child.name, path.join("::"));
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
                // A file can be mounted twice. rustc then has two modules; here the first path counts.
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

    pub(crate) fn reached(&self) -> HashSet<ModuleNodeId> {
        self.paths.keys().copied().collect()
    }
}

fn check_parsed(graph: &ParsedCodeGraph, file: &Path) -> Result<(), ModuleTreeError> {
    match graph.unparsed_files.get(file) {
        Some(error) => Err(ModuleTreeError::SynParserError(Box::new(error.clone()))),
        None => Ok(()),
    }
}

/// Files outside the folder of the root file are not read, so only a file inside it must exist.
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
