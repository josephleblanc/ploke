//! Which functions of `std` run nothing else, by their code: `fn clone(&self) -> Self { *self }` for `u8`.
//!
//! The code is read like that of any package. What is not named here as harmless, or has a gap, makes the function one that is
//! not read. So is one that calls an intrinsic, as `Ord::cmp` of a number does: nobody has judged these yet
//! (`design-std-bodies.md`, the ground).

use std::collections::HashMap;
use std::sync::Arc;

use ploke_core::Answer;

use super::super::{Impls, Ty};
use super::Known;
use super::make::{Places, Source};
use crate::error::SynParserError;
use crate::parser::bodies::{BodyOwnerId, UseKind};
use crate::parser::code::{BlockKind, Code, Expr, OperatorKind, Root};
use crate::parser::graph::GraphAccess;
use crate::parser::nodes::MethodNodeId;
use crate::resolve::impls::TraitKey;
use crate::resolve::type_resolution_v2::bodies::{
    BodyReport, BodyTargetId, CodeUse, LeadTo, uses_in_library,
};

/// The traits whose impls for types of the language are read.
const READ: [&str; 6] = [
    "clone::Clone",
    "cmp::Ord",
    "cmp::PartialEq",
    "cmp::PartialOrd",
    "default::Default",
    "hash::Hash",
];

/// The quiet methods, each by the number of its impl in the record and its own in there. `impls` has the types of the record.
pub(super) fn quiet_methods(
    impls: &Impls<'_>,
    sources: &[Source<'_>],
    places: &Places,
) -> Result<Vec<(usize, usize)>, SynParserError> {
    let asked = asked_methods(impls.links.known, sources, places);
    let mut quiet = Vec::new();
    for (graph, trees) in sources {
        let is_asked = |owner| matches!(owner, BodyOwnerId::Method(id) if asked.contains_key(&id));
        let codes = graph.graph.codes.iter();
        let codes: Vec<Arc<Code>> = codes.filter(|code| is_asked(code.owner)).cloned().collect();
        if codes.is_empty() {
            continue;
        }
        for report in uses_in_library(graph, trees, impls, &codes)? {
            if let BodyOwnerId::Method(id) = report.owner
                && is_quiet(impls, &report)
            {
                quiet.push(asked[&id]);
            }
        }
    }
    Ok(quiet)
}

/// Those that are read.
fn asked_methods(
    known: &Known,
    sources: &[Source<'_>],
    places: &Places,
) -> HashMap<MethodNodeId, (usize, usize)> {
    let paths = &known.std().trait_paths;
    let traits = READ.iter().filter_map(|path| paths.get(*path));
    let traits: Vec<_> = traits.copied().map(TraitKey::Std).collect();
    let nodes = sources.iter().flat_map(|(graph, _)| graph.impls());
    let nodes: HashMap<_, _> = nodes.map(|node| (node.id, node)).collect();
    let mut asked = HashMap::new();
    for (number, id) in places.impls.iter().enumerate() {
        let def = &known.std().impls[number];
        let of_trait = def.of_trait.as_ref().map(|of| &of.key);
        if of_trait.is_some_and(|of| traits.contains(of)) && is_of_language(&def.self_type) {
            let methods = nodes[id].methods.iter().enumerate();
            asked.extend(methods.map(|(at, node)| (node.id, (number, at))));
        }
    }
    asked
}

fn is_of_language(ty: &Ty) -> bool {
    match ty {
        Ty::Builtin(_) | Ty::Never | Ty::Reference(false, _) => true,
        Ty::Tuple(parts) => parts.is_empty(),
        _ => false,
    }
}

/// Whether it calls nothing, drops nothing and cannot panic, for all types that it can be used with.
fn is_quiet(impls: &Impls<'_>, report: &BodyReport<'_>) -> bool {
    let code = report.code;
    matches!(code.root, Root::Code(_))
        && code.unread.is_empty()
        && code.in_one.is_empty()
        && code.attributes.iter().all(|own| !own.is_open)
        && code.exprs.iter().all(|(_, expr)| is_quiet_expr(code, expr))
        && code.blocks.iter().all(|(_, own)| own.items.is_empty())
        && report.uses.iter().all(|own| is_quiet_use(impls, own))
}

fn is_quiet_expr(code: &Code, expr: &Expr) -> bool {
    match expr {
        Expr::Path(_)
        | Expr::Literal(_)
        | Expr::If { .. }
        | Expr::Let { .. }
        | Expr::Match { .. }
        | Expr::Lazy(..)
        | Expr::Struct { .. }
        | Expr::Field { .. }
        | Expr::Assign { .. }
        | Expr::Ref { .. }
        | Expr::Cast { .. }
        | Expr::Tuple(_)
        | Expr::Array(_)
        | Expr::Return(_)
        // What these run is among the uses.
        | Expr::Call(_)
        | Expr::MethodCall(_) => true,
        Expr::Block(kind, _) => match kind {
            BlockKind::Plain | BlockKind::Labeled(_) | BlockKind::Unsafe => true,
            BlockKind::Const | BlockKind::Async { .. } | BlockKind::Try => false,
        },
        Expr::Operator(id) => match code[*id].kind {
            OperatorKind::Deref
            | OperatorKind::Not
            | OperatorKind::Equal(_)
            | OperatorKind::Order(_) => true,
            // Arithmetic and an index can panic.
            OperatorKind::Neg
            | OperatorKind::Index
            | OperatorKind::Math(_)
            | OperatorKind::MathAssign(_)
            | OperatorKind::Try
            | OperatorKind::Await => false,
        },
        Expr::Loop { .. }
        | Expr::While { .. }
        | Expr::For(_)
        | Expr::Closure(_)
        | Expr::Repeat { .. }
        | Expr::Range { .. }
        | Expr::Break { .. }
        | Expr::Continue { .. }
        | Expr::Yield(_)
        | Expr::Macro(_)
        | Expr::Underscore
        | Expr::Unread => false,
    }
}

fn is_quiet_use(impls: &Impls<'_>, own: &CodeUse<'_>) -> bool {
    let Answer::All(leads) = &own.leads else {
        // What a type is called says nothing about what runs.
        return own.kind == UseKind::Type;
    };
    let is_constructor = |to: &LeadTo| match to {
        LeadTo::Item(id) => matches!(id, BodyTargetId::Variant(_) | BodyTargetId::Struct(_)),
        // `Some` of the prelude, or `core::option::Option::Some`
        LeadTo::Outside(path) => impls.variant_of_std(path, Vec::new()).is_some(),
        LeadTo::Elsewhere(_) | LeadTo::InCode | LeadTo::Foreign(_) => false,
    };
    match own.kind {
        UseKind::Type | UseKind::Literal | UseKind::Pattern => true,
        UseKind::Call | UseKind::Value => leads.iter().all(|lead| is_constructor(&lead.to)),
        UseKind::MethodCall | UseKind::MacroCall | UseKind::Impl => false,
        // Nothing but the language is used.
        UseKind::Operator | UseKind::Deref | UseKind::Drop => leads.is_empty(),
    }
}
