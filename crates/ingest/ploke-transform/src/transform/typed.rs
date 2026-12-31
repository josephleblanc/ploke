//! What is known of the names, types and code of packages before their rows are made. Packages of one run are read together:
//! first the signatures of all of them, then the code of each, whose types can come from the others.

use syn_parser::resolve::type_resolution_v2::TypeRelationReport;
use syn_parser::resolve::unresolved::outside::Exports;
#[cfg(feature = "body_uses")]
use {
    super::body_uses::CodeRows,
    super::replace_crate::{Linked, link_packages},
    crate::schema::create_schema_all,
    cozo::{Db, MemStorage},
    std::sync::{Arc, Mutex, PoisonError},
    syn_parser::discovery::CrateContext,
    syn_parser::error::SynParserError,
    syn_parser::resolve::impls::{Impls, Library, Member as Package, OutsideLinks, libraries},
    syn_parser::resolve::type_resolution_v2::bodies::{Around, CodeReport, resolve_bodies},
    uuid::Uuid,
};

use super::*;

/// A parsed package with the tree of each of its targets.
pub type Parsed<'g> = (&'g ParsedCodeGraph, &'g [ModuleTree]);

/// One package.
pub struct Typed {
    pub(super) names: Names,
    #[cfg(feature = "body_uses")]
    pub(super) code: CodeRows,
    /// See `Package::seen_in_code`.
    #[cfg(feature = "body_uses")]
    pub(super) seen: Vec<String>,
    /// The packages that types can come from.
    #[cfg(feature = "body_uses")]
    pub(super) with: BTreeSet<Uuid>,
}

/// Where names outside of the code lead.
pub(super) struct Names {
    /// In the order of the trees.
    pub(super) reports: Vec<TypeRelationReport>,
    pub(super) exports: Option<Exports>,
}

impl Names {
    fn read((graph, trees): Parsed) -> Result<Self, TransformError> {
        let reports = resolve_types_of_trees(graph, trees).map_err(|err| {
            TransformError::Transformation(format!("typed type relation resolution failed: {err}"))
        })?;
        let exports = exports_of_library(graph, trees).map_err(|err| {
            TransformError::Transformation(format!("cannot tell what the library offers: {err}"))
        })?;
        Ok(Self { reports, exports })
    }

    /// The names that lead to other packages, and those that lead nowhere.
    pub(super) fn missing(
        &self,
        (graph, trees): Parsed,
    ) -> Result<(OutsideNames, OpenNames), TransformError> {
        let mut outside = OutsideNames::default();
        let mut open = OpenNames::default();
        for (tree, report) in trees.iter().zip(&self.reports) {
            outside.add(tree, report);
            open.add(&graph.graph.use_statements, tree, report)?;
        }
        Ok((outside, open))
    }
}

/// Reads packages that are stored in one run, in this order. Of the packages `beside`, their code needs the signatures.
#[cfg(not(feature = "body_uses"))]
pub fn read_together(crates: &[Parsed], _beside: &[Parsed]) -> Result<Vec<Typed>, TransformError> {
    let typed = crates.iter().map(|one| {
        let names = Names::read(*one)?;
        Ok(Typed { names })
    });
    typed.collect()
}

/// Reads packages that are stored in one run, in this order. Of the packages `beside`, their code needs the signatures.
#[cfg(feature = "body_uses")]
pub fn read_together(crates: &[Parsed], beside: &[Parsed]) -> Result<Vec<Typed>, TransformError> {
    let all = [crates, beside].concat();
    let names = all.iter().map(|one| Names::read(*one));
    let names = names.collect::<Result<Vec<_>, _>>()?;
    let together = Together::link(&all, &names)?;
    let names = names.into_iter().take(crates.len());
    let typed = names.enumerate().map(|(at, names)| {
        let code = CodeRows::of(together.code_of(at)?);
        let package = &together.packages[at];
        Ok(Typed {
            names,
            code,
            seen: package.seen_in_code().map_err(unresolved)?,
            with: together.used_by(at)?,
        })
    });
    typed.collect()
}

#[cfg(feature = "body_uses")]
type Libraries<'g> = Vec<Arc<Library<'g>>>;

/// The packages of one run, with what their signatures mean in each other.
#[cfg(feature = "body_uses")]
pub struct Together<'g> {
    /// None for a package alone.
    linked: Option<Linked>,
    crates: Vec<Parsed<'g>>,
    /// In the same order.
    packages: Vec<Package<'g>>,
    /// Those of all packages, once for each record of the standard library that a package is read with.
    libraries: Mutex<Vec<Libraries<'g>>>,
}

#[cfg(feature = "body_uses")]
impl<'g> Together<'g> {
    pub fn read(crates: &[Parsed<'g>]) -> Result<Self, TransformError> {
        let names = crates.iter().map(|one| Names::read(*one));
        Self::link(crates, &names.collect::<Result<Vec<_>, _>>()?)
    }

    fn link(crates: &[Parsed<'g>], names: &[Names]) -> Result<Self, TransformError> {
        let linked = match crates {
            [_] => None,
            _ => Some(link(crates, names)?),
        };
        let packages = crates.iter().map(|(graph, trees)| {
            let links = match &linked {
                Some(linked) => linked.links_of(context_of(graph)?.namespace)?,
                None => OutsideLinks::default(),
            };
            Package::read(graph, trees, links).map_err(unresolved)
        });
        Ok(Self {
            packages: packages.collect::<Result<_, _>>()?,
            libraries: Mutex::default(),
            crates: crates.to_vec(),
            linked,
        })
    }

    /// The packages of this run that the one at this position depends on, also through others.
    fn used_by(&self, at: usize) -> Result<BTreeSet<Uuid>, TransformError> {
        let namespace = context_of(self.crates[at].0)?.namespace;
        let linked = self.linked.as_ref();
        Ok(linked.map_or_else(BTreeSet::new, |linked| linked.used_by(namespace)))
    }

    /// The packages of [`Self::used_by`].
    fn members_of(&self, at: usize) -> Result<Vec<&Package<'g>>, TransformError> {
        let places = self.places_of(at)?.into_iter();
        Ok(places.map(|at| &self.packages[at]).collect())
    }

    /// Where they are in this run.
    fn places_of(&self, at: usize) -> Result<Vec<usize>, TransformError> {
        let used = self.used_by(at)?;
        let mut places = Vec::new();
        for (at, package) in self.packages.iter().enumerate() {
            if used.contains(&context_of(package.graph())?.namespace) {
                places.push(at);
            }
        }
        Ok(places)
    }

    /// The libraries of [`Self::members_of`].
    fn libraries_of(&self, at: usize) -> Result<Libraries<'g>, TransformError> {
        let user = &self.packages[at];
        let places = self.places_of(at)?;
        let mut all = self
            .libraries
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let is_for = |own: &&Libraries<'g>| own.iter().all(|own| own.is_for(user));
        let known = match all.iter().find(is_for) {
            Some(known) => known,
            None => {
                let members = self.packages.iter().enumerate();
                let members = members.map(|(at, own)| Ok((own, self.places_of(at)?)));
                let members = members.collect::<Result<Vec<_>, TransformError>>()?;
                all.push(libraries(user, &members).map_err(unresolved)?);
                all.last().expect("just added")
            }
        };
        Ok(places.into_iter().map(|at| known[at].clone()).collect())
    }

    /// The impls that each target of the package at this position can use, in the order of the trees.
    pub fn impls_of(&self, at: usize) -> Result<Vec<Impls<'g>>, TransformError> {
        let libraries = self.libraries_of(at)?;
        let impls = self.packages[at].impls_beside(&self.members_of(at)?, &libraries);
        impls.map_err(unresolved)
    }

    /// What the code of the package at this position names.
    pub fn code_of(&self, at: usize) -> Result<CodeReport<'g>, TransformError> {
        let (package, trees) = (&self.packages[at], self.crates[at].1);
        let Some(linked) = &self.linked else {
            let around = Around {
                members: &[],
                libraries: &[],
                lookup: &|_| None,
                known: None,
            };
            return resolve_bodies(package, trees, around).map_err(unresolved);
        };
        let members = self.members_of(at)?;
        let libraries = self.libraries_of(at)?;
        let names = linked.names_in(context_of(package.graph())?.namespace);
        let around = Around {
            members: &members,
            libraries: &libraries,
            lookup: &|paths| names.lead_to(paths),
            known: None,
        };
        let code = resolve_bodies(package, trees, around).map_err(unresolved);
        names.finish()?;
        code
    }
}

/// Stores only what says where names lead, in a database of its own: the same rows and the same lookup as for the packages
/// that are stored.
#[cfg(feature = "body_uses")]
fn link(crates: &[Parsed], names: &[Names]) -> Result<Linked, TransformError> {
    let db = Db::new(MemStorage::default())?;
    db.initialize()?;
    create_schema_all(&db)?;
    let mut changes = Vec::new();
    let mut namespaces = BTreeSet::new();
    for (parsed, names) in crates.iter().zip(names) {
        let context = context_of(parsed.0)?;
        let rows = ParsedRows::new(&db)?;
        transform_crate_context(&rows, context.clone())?;
        transform_dependencies(&rows, context)?;
        let (outside, open) = names.missing(*parsed)?;
        outside.transform(&rows)?;
        open.transform(&rows, context.namespace)?;
        if let Some(exports) = &names.exports {
            transform_exports(&rows, exports, context.namespace)?;
        }
        changes.push(compare_crate(rows)?.write_unlinked(&db)?);
        namespaces.insert(context.namespace);
    }
    link_packages(&db, &changes, &BTreeSet::new())?;
    Linked::read(db, &namespaces)
}

#[cfg(feature = "body_uses")]
fn context_of(graph: &ParsedCodeGraph) -> Result<&CrateContext, TransformError> {
    let context = graph.crate_context.as_ref();
    context.ok_or_else(|| TransformError::Transformation("a graph without its crate".to_string()))
}

#[cfg(feature = "body_uses")]
fn unresolved(err: SynParserError) -> TransformError {
    TransformError::Transformation(format!("the code could not be resolved: {err}"))
}
