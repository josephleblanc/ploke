//! Which functions of `std` run nothing else, by their code: `fn clone(&self) -> Self { *self }` for `u8`.
//!
//! The code is read like that of any package. What is not named here as harmless, or has a gap, makes the function one that is
//! not read. So is one that calls an intrinsic, as `Ord::cmp` of a number does: nobody has judged these yet
//! (`design-std-bodies.md`, the ground).

use std::collections::HashSet;
use std::sync::Arc;

use ploke_core::Answer;

use super::super::{ImplKey, Impls, Ty};
use super::make::Source;
use super::names::{Named, Shelf};
use crate::error::SynParserError;
use crate::parser::bodies::{BodyOwnerId, UseKind};
use crate::parser::code::{BlockKind, Code, Expr, OperatorKind, Root};
use crate::parser::nodes::{MethodNodeId, PrimaryNodeId, TraitNodeId};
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

pub(super) fn quiet_methods(
    impls: &Impls<'_>,
    sources: &[Source<'_>],
    shelf: &Shelf<'_>,
) -> Result<HashSet<MethodNodeId>, SynParserError> {
    let traits: HashSet<TraitNodeId> = READ
        .iter()
        .flat_map(|path| {
            let path = format!("std::{path}");
            let path: Vec<_> = path.split("::").map(str::to_string).collect();
            shelf.at(&path).into_iter().filter_map(|named| match named {
                Named::Type(PrimaryNodeId::Trait(id)) => Some(id),
                _ => None,
            })
        })
        .collect();
    let mut asked = HashSet::new();
    for def in &impls.own {
        let of_trait = def.of_trait.as_ref().map(|of| &of.key);
        if let (ImplKey::Own(id), Some(TraitKey::Own(of_trait))) = (def.key, of_trait)
            && traits.contains(of_trait)
            && is_of_language(&def.self_type)
        {
            let methods = impls.links.impl_nodes[&id].methods.iter();
            asked.extend(methods.map(|node| BodyOwnerId::from(node.id)));
        }
    }
    let mut quiet = HashSet::new();
    for (graph, trees) in sources {
        let codes = graph.graph.codes.iter();
        let codes: Vec<Arc<Code>> = codes
            .filter(|code| asked.contains(&code.owner))
            .cloned()
            .collect();
        if codes.is_empty() {
            continue;
        }
        for report in uses_in_library(graph, trees, impls, &codes)? {
            if let BodyOwnerId::Method(id) = report.owner
                && is_quiet(&report)
            {
                quiet.insert(id);
            }
        }
    }
    Ok(quiet)
}

fn is_of_language(ty: &Ty) -> bool {
    match ty {
        Ty::Builtin(_) | Ty::Never | Ty::Reference(false, _) => true,
        Ty::Tuple(parts) => parts.is_empty(),
        _ => false,
    }
}

/// Whether it calls nothing, drops nothing and cannot panic, for all types that it can be used with.
fn is_quiet(report: &BodyReport<'_>) -> bool {
    let code = report.code;
    matches!(code.root, Root::Code(_))
        && code.unread.is_empty()
        && code.in_one.is_empty()
        && code.attributes.iter().all(|own| !own.is_open)
        && code.exprs.iter().all(|(_, expr)| is_quiet_expr(code, expr))
        && code.blocks.iter().all(|(_, own)| own.items.is_empty())
        && report.uses.iter().all(is_quiet_use)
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

fn is_quiet_use(own: &CodeUse<'_>) -> bool {
    let Answer::All(leads) = &own.leads else {
        // What a type is called says nothing about what runs.
        return own.kind == UseKind::Type;
    };
    let is_constructor = |to: &LeadTo| match to {
        LeadTo::Item(id) => matches!(id, BodyTargetId::Variant(_) | BodyTargetId::Struct(_)),
        // `Some` of the prelude leads into the table that is written by hand. `Option` in the source is another type then, so the
        // types of such a function contradict each other, and nothing in it is known.
        LeadTo::Outside(_) | LeadTo::Elsewhere(_) | LeadTo::InCode | LeadTo::Foreign(_) => false,
    };
    match own.kind {
        UseKind::Type | UseKind::Literal | UseKind::Pattern => true,
        UseKind::Call | UseKind::Value => leads.iter().all(|lead| is_constructor(&lead.to)),
        UseKind::MethodCall | UseKind::MacroCall | UseKind::Impl => false,
        // Nothing but the language is used.
        UseKind::Operator | UseKind::Deref | UseKind::Drop => leads.is_empty(),
    }
}
