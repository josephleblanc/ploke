//! What is known of the names, types and code of packages before their rows are made. Packages of one run are read together:
//! first the signatures of all of them, then the code of each, whose types can come from the others.

use std::sync::Arc;

use syn_parser::parser::code::Code;
use syn_parser::resolve::type_resolution_v2::TypeRelationReport;
use syn_parser::resolve::unresolved::outside::Exports;
#[cfg(feature = "body_uses")]
use {
    super::body_uses::CodeRows,
    super::replace_crate::{Linked, link_packages},
    crate::schema::create_schema_all,
    cozo::{Db, MemStorage},
    ploke_core::Answer,
    std::cmp::Reverse,
    syn_parser::discovery::CrateContext,
    syn_parser::error::SynParserError,
    syn_parser::in_parallel,
    syn_parser::resolve::impls::{AssocId, Impls, Member as Package, OutsideLinks, Unlisted},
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
pub struct Names {
    /// In the order of the trees.
    pub(super) reports: Vec<TypeRelationReport>,
    pub(super) exports: Option<Exports>,
}

impl Names {
    fn read((graph, trees): Parsed) -> Result<Self, TransformError> {
        let reports = tracing::info_span!("index/read code/signatures: types")
            .in_scope(|| resolve_types_of_trees(graph, trees))
            .map_err(|err| {
                TransformError::Transformation(format!(
                    "typed type relation resolution failed: {err}"
                ))
            })?;
        let exports = tracing::info_span!("index/read code/signatures: exports")
            .in_scope(|| exports_of_library(graph, trees))
            .map_err(|err| {
                TransformError::Transformation(format!(
                    "cannot tell what the library offers: {err}"
                ))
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

#[cfg(not(feature = "body_uses"))]
pub(super) fn read_codes(
    crates: &[Parsed],
    _codes: Vec<Vec<Arc<Code>>>,
    beside: &[Parsed],
) -> Result<Vec<Typed>, TransformError> {
    read_together(crates, beside)
}

/// Reads packages that are stored in one run, in this order. Of the packages `beside`, their code needs the signatures.
#[cfg(feature = "body_uses")]
pub fn read_together(crates: &[Parsed], beside: &[Parsed]) -> Result<Vec<Typed>, TransformError> {
    let codes = crates.iter().map(|(graph, _)| graph.graph.codes.clone());
    read_codes(crates, codes.collect(), beside)
}

/// The same where the code of each package was taken out of its graph. It is gone as soon as it is read.
#[cfg(feature = "body_uses")]
pub(super) fn read_codes(
    crates: &[Parsed],
    codes: Vec<Vec<Arc<Code>>>,
    beside: &[Parsed],
) -> Result<Vec<Typed>, TransformError> {
    let all = [crates, beside].concat();
    let names = all.iter().map(|one| Names::read(*one));
    let names = names.collect::<Result<Vec<_>, _>>()?;
    let together = Together::link(&all, &names)?;
    let mut each: Vec<_> = names.into_iter().zip(codes).enumerate().collect();
    // The largest first, so that at the end no thread waits for it, and its code is gone early.
    each.sort_by_key(|(_, (_, codes))| Reverse(codes.len()));
    let typed = in_parallel(each, |(at, (names, codes))| {
        let code = together.code_in(at, &codes)?;
        let typed = together.typed_of(at, names, code)?;
        drop(codes);
        Ok((at, typed))
    });
    let typed = typed.map_err(unresolved)?.into_iter();
    let typed = typed.collect::<Result<BTreeMap<_, _>, TransformError>>()?;
    Ok(typed.into_values().collect())
}

/// See [`Together::runs_of_traits`].
#[cfg(feature = "body_uses")]
pub type RunsOfTraits = BTreeMap<AssocId, (BTreeSet<AssocId>, Vec<Unlisted>)>;

/// The packages of one run, with what their signatures mean in each other.
#[cfg(feature = "body_uses")]
pub struct Together<'g> {
    /// None for a package alone.
    linked: Option<Linked>,
    crates: Vec<Parsed<'g>>,
    /// In the same order.
    packages: Vec<Package<'g>>,
}

#[cfg(feature = "body_uses")]
impl<'g> Together<'g> {
    pub fn read(crates: &[Parsed<'g>]) -> Result<Self, TransformError> {
        Self::read_with_names(crates).map(|(together, _)| together)
    }

    /// The same, with what the names of each package lead to, in the order of the crates: [`Self::typed_of`] needs them.
    pub fn read_with_names(crates: &[Parsed<'g>]) -> Result<(Self, Vec<Names>), TransformError> {
        let names = crates.iter().map(|one| Names::read(*one));
        let names = names.collect::<Result<Vec<_>, _>>()?;
        let together = Self::link(crates, &names)?;
        Ok((together, names))
    }

    /// What is stored of the package at this position: the rows of its code, as [`read_codes`] makes them, from what its
    /// code came to. Whoever has the report makes the rows from it; the code is not read a second time for them.
    pub fn typed_of(
        &self,
        at: usize,
        names: Names,
        code: CodeReport<'_>,
    ) -> Result<Typed, TransformError> {
        let package = &self.packages[at];
        Ok(Typed {
            names,
            code: CodeRows::of(code),
            seen: package.seen_in_code().map_err(unresolved)?,
            with: self.used_by(at)?,
        })
    }

    fn link(crates: &[Parsed<'g>], names: &[Names]) -> Result<Self, TransformError> {
        let linked = match crates {
            [_] => None,
            _ => Some(
                tracing::info_span!("index/read code/link names")
                    .in_scope(|| link(crates, names))?,
            ),
        };
        let packages = crates.iter().map(|(graph, trees)| {
            let links = match &linked {
                Some(linked) => linked.links_of(context_of(graph)?.namespace)?,
                None => OutsideLinks::default(),
            };
            tracing::info_span!("index/read code/impls of package")
                .in_scope(|| Package::read(graph, trees, links))
                .map_err(unresolved)
        });
        Ok(Self {
            packages: packages.collect::<Result<_, _>>()?,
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

    /// The packages of [`Self::used_by`], in an order of their own. That of the run depends on which of them are read only for
    /// their signatures, and the order of the impls decides in which order an answer names them.
    fn members_of(&self, at: usize) -> Result<Vec<&Package<'g>>, TransformError> {
        let used = self.used_by(at)?;
        let mut members = BTreeMap::new();
        for package in &self.packages {
            let namespace = context_of(package.graph())?.namespace;
            if used.contains(&namespace) {
                members.insert(namespace, package);
            }
        }
        Ok(members.into_values().collect())
    }

    /// The impls that each target of the package at this position can use, in the order of the trees.
    pub fn impls_of(&self, at: usize) -> Result<Vec<Impls<'g>>, TransformError> {
        let impls = self.packages[at].impls(&self.members_of(at)?);
        impls.map_err(unresolved)
    }

    /// For each item of a trait of these packages: what a call can run that knows only the trait, in any target of any of
    /// them, and why there can be more.
    pub fn runs_of_traits(&self) -> Result<RunsOfTraits, TransformError> {
        let mut all: RunsOfTraits = BTreeMap::new();
        for at in 0..self.packages.len() {
            let members = self.members_of(at)?;
            let targets = self.packages[at].with_others(&members);
            for target in 0..self.crates[at].1.len() {
                let impls = targets.impls(target).map_err(unresolved)?;
                for (item, runs) in impls.runs_of_traits() {
                    let (runs, gaps) = match runs {
                        Answer::All(runs) => (runs, Vec::new()),
                        Answer::AtLeast(part) => (part.found.clone(), part.gaps().to_vec()),
                    };
                    let (known, open) = all.entry(item).or_default();
                    known.extend(runs);
                    // The packages above are among these.
                    let gaps = gaps.into_iter().filter(|gap| *gap != Unlisted::Above);
                    for gap in gaps {
                        if !open.contains(&gap) {
                            open.push(gap);
                        }
                    }
                }
            }
        }
        Ok(all)
    }

    /// What the code of the package at this position names.
    pub fn code_of(&self, at: usize) -> Result<CodeReport<'g>, TransformError> {
        self.code_in(at, &self.crates[at].0.graph.codes)
    }

    /// The same for a graph from which `codes` were taken: the code is this list, and the graph is asked for its impls
    /// without it, as the packages beside it ask theirs.
    pub fn code_in<'c>(
        &self,
        at: usize,
        codes: &'c [Arc<Code>],
    ) -> Result<CodeReport<'c>, TransformError> {
        let (package, trees) = (&self.packages[at], self.crates[at].1);
        let Some(linked) = &self.linked else {
            let around = Around {
                members: &[],
                lookup: &|_| None,
            };
            return resolve_bodies(package, codes, trees, around).map_err(unresolved);
        };
        let members = self.members_of(at)?;
        let names = linked.names_in(context_of(package.graph())?.namespace);
        let around = Around {
            members: &members,
            lookup: &|paths| names.lead_to(paths),
        };
        let code = resolve_bodies(package, codes, trees, around).map_err(unresolved);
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
