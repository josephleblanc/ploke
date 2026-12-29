//! What merging the files of a package changes, and that it changes nothing else.
//!
//! Before this file, `module_files.rs`, `path_attribute.rs` and `mod_tree_construction.rs` looked at the paths of some
//! modules and at some links, `test_targets.rs` at the names of functions that are kept, and `backlink_imports*.rs` at
//! single imports. The gaps:
//!
//! - No test compared the items before and after, so a value that merging loses or changes was not noticed.
//! - A link too many was not noticed, and in most fixtures a missing one was not either.
//!
//! Here the expected graph and trees are made from the files parsed by themselves, whose nodes the tables compare. What is
//! different has to be written down in [`packages`]: files that `#[path]` puts elsewhere, files that nobody uses, and
//! what each import brings in. The link from `mod name;` to its file follows from the paths of both.

mod packages;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use packages::{Imports, Package, package};
use ploke_test_tables::fixtures::{FixtureFile, fixture_names};
use ploke_test_tables::graphs::{self, Contents};
use ploke_test_tables::names::Names;
use ploke_test_tables::{merged_fixture, parsed_fixture, relations};
use syn_parser::parser::graph::{CodeGraph, GraphAccess};
use syn_parser::parser::nodes::{AnyNodeId, ImportNodeId, ModuleNode, ModuleNodeId, PrimaryNodeId};
use syn_parser::parser::relations::SyntacticRelation::{self, *};
use syn_parser::{ModuleTree, ParsedCodeGraph};

/// A file with its modules as they have to be after merging.
struct Placed {
    /// From the folder of the package.
    name: String,
    file: FixtureFile,
    modules: Vec<ModuleNode>,
}

impl Placed {
    fn new(package: &Package, graph: &'static ParsedCodeGraph) -> Self {
        let file = FixtureFile::of_graph(package.name, graph);
        let name = file
            .path
            .strip_prefix("tests/fixture_crates")
            .expect("a fixture");
        let name = name.strip_prefix(package.name).expect("in its package");
        let name = name.display().to_string();
        let mut modules = graph.modules().to_vec();
        let guess = root(&modules).path.clone();
        if let Some((_, path)) = package.moved.iter().find(|(file, _)| *file == name) {
            assert_ne!(guess, split(path), "{name} does not move");
            for module in &mut modules {
                module.path.splice(..guess.len(), split(path));
                module.name = module.path.last().expect("a name").clone();
            }
        }
        Self {
            name,
            file,
            modules,
        }
    }

    fn root(&self) -> &ModuleNode {
        root(&self.modules)
    }

    /// As it has to be in the merged graph.
    fn graph(&self) -> CodeGraph {
        CodeGraph {
            modules: self.modules.clone(),
            ..self.file.graph.graph.clone()
        }
    }
}

fn root(modules: &[ModuleNode]) -> &ModuleNode {
    let root = modules.iter().find(|module| module.is_file_based());
    root.expect("a file is a module")
}

fn split(path: &str) -> Vec<String> {
    path.split("::").map(str::to_string).collect()
}

/// A target with the files that it uses.
struct Target<'a> {
    root: &'a Placed,
    files: Vec<&'a Placed>,
    links: Vec<SyntacticRelation>,
}

impl<'a> Target<'a> {
    /// Follows the `mod name;` from the root file to the files with the same path.
    fn find(package: &Package, all: &'a [Placed], root: &'a Placed) -> Self {
        let mut files = vec![root];
        let mut links = Vec::new();
        let mut next = 0;
        while let Some(file) = files.get(next).copied() {
            next += 1;
            for module in file.modules.iter().filter(|module| module.is_decl()) {
                let path = module.path.join("::");
                let is_here = |list: &[(&str, &str)]| list.iter().any(|(own, _)| *own == path);
                let again = package.again.iter().find(|(own, _)| *own == path);
                let target = all.iter().find(|other| match again {
                    Some((_, name)) => other.name == *name,
                    None => other.root().path == module.path && other.name != root.name,
                });
                let Some(target) = target else {
                    let known = is_here(package.fileless);
                    assert!(known, "{}: no file for `mod {path};`", package.name);
                    continue;
                };
                assert!(
                    !is_here(package.fileless),
                    "`mod {path};` has {}",
                    target.name
                );
                let (source, has_path) = (module.id, has_path(module));
                let target_id = target.root().id;
                links.push(match has_path {
                    true => CustomPath {
                        source,
                        target: target_id,
                    },
                    false => ResolvesToDefinition {
                        source,
                        target: target_id,
                    },
                });
                if files.iter().all(|file| file.name != target.name) {
                    files.push(target);
                }
            }
        }
        Self { root, files, links }
    }
}

fn has_path(module: &ModuleNode) -> bool {
    let mut names = module.attributes.iter().map(|attribute| &attribute.name);
    names.any(|name| name == "path")
}

/// A package with everything that the tests compare.
struct Merged {
    package: Package,
    files: Vec<Placed>,
    names: Names,
    graph: &'static ParsedCodeGraph,
    trees: &'static [ModuleTree],
    items: HashMap<String, Vec<PrimaryNodeId>>,
}

impl Merged {
    fn new(fixture: &str) -> Self {
        let package = package(fixture);
        let files = parsed_fixture(fixture).iter();
        let files: Vec<_> = files.map(|graph| Placed::new(&package, graph)).collect();
        let mut names = Names::default();
        for placed in &files {
            names.add_file(&placed.file);
        }
        let (graph, trees) = merged_fixture(fixture);
        let mut merged = Self {
            package,
            files,
            names,
            graph,
            trees,
            items: HashMap::new(),
        };
        merged.items = merged.find_items();
        merged
    }

    fn targets(&self) -> Vec<Target<'_>> {
        let context = self.graph.crate_context().expect("a package has a context");
        let roots = context.targets.iter().map(|target| {
            let mut files = self.files.iter();
            let root = files.find(|placed| placed.file.graph.file_path == target.root);
            root.expect("the root file of a target is parsed")
        });
        roots
            .map(|root| Target::find(&self.package, &self.files, root))
            .collect()
    }

    /// The items by the names that [`packages`] gives them.
    fn find_items(&self) -> HashMap<String, Vec<PrimaryNodeId>> {
        let targets = self.targets();
        let mut items: HashMap<_, Vec<_>> = HashMap::new();
        for placed in &self.files {
            let Some(target) = targets.iter().find(|target| {
                let mut files = target.files.iter();
                files.any(|file| file.name == placed.name)
            }) else {
                continue;
            };
            let prefix = match targets.len() {
                1 => String::new(),
                _ => format!("{}: ", target.root.name),
            };
            let paths = placed
                .modules
                .iter()
                .map(|module| (module.id, module.path.join("::")));
            let paths: HashMap<_, _> = paths.collect();
            let root = placed.root().id;
            items
                .entry(format!("{prefix}{}", paths[&root]))
                .or_default()
                .push(root.into());
            for relation in placed.file.graph.relations() {
                if let Contains { source, target } = relation {
                    let name = &placed.file.source.names[&AnyNodeId::from(*target)];
                    let name = format!("{prefix}{} {name}", paths[source]);
                    items.entry(name).or_default().push(*target);
                }
            }
        }
        items
    }

    /// The item with a name of [`packages`].
    fn item(&self, name: &str) -> PrimaryNodeId {
        match self.items.get(name).map(Vec::as_slice) {
            Some([item]) => *item,
            Some(_) => panic!("{}: two items are `{name}`", self.package.name),
            None => panic!("{}: no item is `{name}`", self.package.name),
        }
    }

    fn import_link(&self, source: &str, import: &str) -> SyntacticRelation {
        let target = ImportNodeId::try_from(AnyNodeId::from(self.item(import)));
        ImportedBy {
            source: self.item(source),
            target: target.unwrap_or_else(|_| panic!("`{import}` is no import")),
        }
    }

    /// The links to imports that `tree` has to have, those to the imports of its own files.
    fn import_links(&self, target: &Target, tree: &ModuleTree) -> Vec<SyntacticRelation> {
        let lists = match self.package.imports {
            Imports::Listed(lists) => lists,
            // Those that are there, each once.
            Imports::CheckedIn(_) => {
                let links = tree.tree_relations().iter().map(|relation| *relation.rel());
                let links = links.filter(|relation| matches!(relation, ImportedBy { .. }));
                let links: BTreeSet<_> = links.collect();
                return links.into_iter().collect();
            }
        };
        let mut links = Vec::new();
        for (import, sources) in lists.iter().copied().flatten() {
            links.extend(
                sources
                    .iter()
                    .map(|source| self.import_link(source, import)),
            );
        }
        for fault in self.package.faults {
            for source in fault.missing {
                let link = self.import_link(source, fault.import);
                let index = links.iter().position(|one| *one == link);
                links.remove(index.expect("the lists have what is missing"));
            }
            let extra = fault
                .extra
                .iter()
                .map(|source| self.import_link(source, fault.import));
            links.extend(extra);
        }
        let imports = target
            .files
            .iter()
            .flat_map(|file| file.file.graph.use_statements());
        let imports: HashSet<_> = imports.map(|import| AnyNodeId::from(import.id)).collect();
        links.retain(|link| imports.contains(&link.target()));
        links
    }

    /// The known faults of the package, for the message.
    fn faults(&self) -> String {
        let faults = self.package.faults.iter();
        let faults =
            faults.map(|fault| format!("  known fault of `{}`: {}\n", fault.import, fault.reason));
        faults.collect()
    }
}

/// The items of a package are those of the files that its targets use. Only the paths of modules change.
#[test]
fn merging_keeps_each_item_as_it_was() {
    let mut messages = String::new();
    for fixture in fixture_names() {
        let merged = Merged::new(&fixture);
        let targets = merged.targets();
        let used = targets.iter().flat_map(|target| &target.files);
        let used: BTreeMap<_, _> = used.map(|file| (file.name.as_str(), file)).collect();
        let names = merged.files.iter().map(|file| file.name.as_str());
        let unused: BTreeSet<_> = names.filter(|name| !used.contains_key(name)).collect();
        let listed: BTreeSet<_> = merged.package.unused.iter().copied().collect();
        assert_eq!(unused, listed, "{fixture}: the files that no target uses");

        let graphs: Vec<_> = used.values().map(|file| file.graph()).collect();
        let found = Contents::of([&merged.graph.graph]);
        let found = Contents::of(&graphs).differences(&found, &merged.names);
        messages += &graphs::message(&found);
    }
    assert!(messages.is_empty(), "\n{messages}");
}

/// What a graph has besides its items.
#[test]
fn merging_keeps_what_is_known_about_the_package() {
    for fixture in fixture_names() {
        let ParsedCodeGraph {
            file_path,
            crate_namespace,
            graph: _,
            crate_context,
            undecided_cfgs,
            // `unparsed_files` is private, and `parsed_fixture` fails if a file does not parse.
            skipped_targets,
            ..
        } = &merged_fixture(&fixture).0;
        let files = parsed_fixture(&fixture);
        let root = files.iter().find(|file| file.file_path == *file_path);
        let root = root.expect("the path is that of a file");
        assert_eq!(*crate_namespace, root.crate_namespace, "{fixture}");
        let write = |context| serde_json::to_value(context).expect("a context can be written");
        assert!(crate_context.is_some(), "{fixture}");
        assert_eq!(
            write(crate_context),
            write(&root.crate_context),
            "{fixture}"
        );
        let undecided = files.iter().flat_map(|file| &file.undecided_cfgs);
        let undecided: BTreeSet<_> = undecided.cloned().collect();
        assert_eq!(*undecided_cfgs, undecided, "{fixture}");
        assert!(skipped_targets.is_empty(), "{fixture}");
    }
}

/// The tree of a target has the relations of the files that the target uses, the link from each `mod name;` to its file, and
/// from each item to the imports that bring it in.
#[test]
fn each_tree_has_the_relations_of_its_files_and_the_links_between_them() {
    let mut messages = String::new();
    for fixture in fixture_names() {
        let merged = Merged::new(&fixture);
        let targets = merged.targets();
        assert_eq!(targets.len(), merged.trees.len(), "{fixture}");
        for target in targets {
            let id = target.root.root().id;
            let tree = merged.trees.iter().find(|tree| tree.root() == id);
            let tree = tree.unwrap_or_else(|| panic!("{fixture}: no tree of {}", target.root.name));

            let relations = target
                .files
                .iter()
                .flat_map(|file| file.file.graph.relations());
            let mut expected: Vec<_> = relations.copied().collect();
            expected.extend(&target.links);
            expected.extend(merged.import_links(&target, tree));
            let found = tree.tree_relations().iter().map(|relation| *relation.rel());
            let wrong = relations::compare(expected, found);
            messages += &relations::message(&wrong, &merged.names);
            if !wrong.is_empty() {
                messages += &merged.faults();
            }

            let expected = target.files.iter().flat_map(|file| &file.modules);
            let expected: BTreeMap<ModuleNodeId, _> =
                expected.map(|node| (node.id, node)).collect();
            let found: BTreeMap<_, _> = tree
                .modules()
                .iter()
                .map(|(id, node)| (*id, node))
                .collect();
            assert_eq!(
                found, expected,
                "{fixture}: the modules of {}",
                target.root.name
            );
        }
    }
    assert!(messages.is_empty(), "\n{messages}");
}

/// A value that is not the same, and an element that is lost or doubled.
#[test]
fn a_change_of_any_value_of_a_graph_is_reported() {
    let merged = Merged::new("fixture_rare_items");
    let contents = Contents::of([&merged.graph.graph]);
    let count = contents.assert_each_change_is_reported(&merged.names);
    println!("{count} changes");
    assert!(count > 1000);
}
