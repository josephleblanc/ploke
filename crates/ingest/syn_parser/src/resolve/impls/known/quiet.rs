//! What the functions of `std` do, by their code: `fn clone(&self) -> Self { *self }` of `u8` does nothing, and that of
//! `Option<T>` calls the `clone` of `T`.
//!
//! The code is read like that of any package. What is not named here as harmless, or has a gap, makes the function one that is
//! not read. So is one that is an intrinsic, has an `unsafe` block or calls such a one, as `Ord::cmp` of a number does: nobody
//! has judged these yet (`design-std-bodies.md`, the ground).

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Arc;

use super::super::ty::{CodeOf, CodeTy, Const, Leaf, PackageId, ParamKey, StdId, put_for};
use super::super::{Arg, AssocId, CodeOwner, Impls, SchemeOf, Ty, TypeKey};
use super::make::{Places, Source};
use super::{Known, StdItem, Step, StepArg};
use crate::error::SynParserError;
use crate::parser::bodies::BodyOwnerId;
use crate::parser::code::{BlockKind, Code, Expanded, Expr, OperatorKind, Root};
use crate::parser::graph::GraphAccess;
use crate::parser::nodes::{Abi, Attribute, FnHeader};
use crate::parser::std_source::{Effect, effect_of};
use crate::resolve::type_resolution_v2::bodies::{CodeStep, uses_in_library};

/// What each function does whose code is read. `impls` has the types of the record.
pub(super) fn steps_in(
    impls: &Impls<'_>,
    sources: &[Source<'_>],
    places: &Places,
) -> Result<Vec<(StdItem, Vec<Step>)>, SynParserError> {
    let items = items_of(impls.links.known, sources, places);
    let mut read = HashMap::new();
    for (graph, trees) in sources {
        let codes = graph.graph.codes.iter();
        let codes = codes.filter(|code| items.contains_key(&code.owner) && is_quiet_code(code));
        let codes: Vec<Arc<Code>> = codes.cloned().collect();
        if codes.is_empty() {
            continue;
        }
        for (report, steps) in uses_in_library(graph, trees, impls, &codes)? {
            let item = items[&report.owner];
            if let Some(steps) = steps
                && let Some(steps) = as_recorded(impls, &items, (report.owner, item), steps)?
            {
                read.insert(item, steps);
            }
        }
    }
    // What calls a function that is not read is not read either.
    loop {
        let is_read = |step: &Step| match step {
            Step::Call(StdItem::OfTrait(..), _) => true,
            Step::Call(item, _) => read.contains_key(item),
            Step::Value(_) | Step::Drop(_) | Step::DropGiven(_) => true,
        };
        let left = read.iter().filter(|(_, steps)| !steps.iter().all(is_read));
        let left: Vec<_> = left.map(|(item, _)| *item).collect();
        if left.is_empty() {
            break;
        }
        for item in left {
            read.remove(&item);
        }
    }
    let mut read: Vec<_> = read.into_iter().collect();
    read.sort_by_key(|(item, _)| *item);
    Ok(read)
}

/// The functions that can be read, by their place in the record.
fn items_of(
    known: &Known,
    sources: &[Source<'_>],
    places: &Places,
) -> HashMap<BodyOwnerId, StdItem> {
    let mut items = HashMap::new();
    let numbers = places.impls.iter().enumerate();
    let numbers: HashMap<_, _> = numbers.map(|(at, id)| (*id, at)).collect();
    for (graph, _) in sources {
        for node in graph.functions() {
            if can_be_read(&node.header, &node.attributes) && node.variadic.is_none() {
                let item = StdItem::Function(places.function(node.id));
                items.insert(BodyOwnerId::Function(node.id), item);
            }
        }
        for node in graph.impls() {
            let Some(at) = numbers.get(&node.id) else {
                continue;
            };
            let of = StdId::new(PackageId::STD, *at);
            for (own, at) in node.methods.iter().zip(0..) {
                if can_be_read(&own.header, &own.attributes) && own.variadic.is_none() {
                    items.insert(BodyOwnerId::Method(own.id), StdItem::OfImpl(of, at));
                }
            }
        }
        for node in graph.traits() {
            let of = places.of_trait(node.id);
            for own in &node.methods {
                if can_be_read(&own.header, &own.attributes)
                    && own.variadic.is_none()
                    && let Some(at) = known.method(of, &own.name)
                {
                    let item = StdItem::OfTrait(of, at as u32);
                    items.insert(BodyOwnerId::Method(own.id), item);
                }
            }
        }
    }
    items
}

/// Whether the code that is written is all that runs, and no promise of the caller is needed for it.
fn can_be_read(header: &FnHeader, attributes: &[Attribute]) -> bool {
    let is_harmless = |own: &Attribute| match own.name.as_str() {
        // It has no more than assembly in it, or runs while rustc does.
        "naked" | "rustc_comptime" => false,
        // Who can name it.
        "unstable" => true,
        name => {
            let path: Vec<_> = name
                .split("::")
                .map(|name| name.trim().to_string())
                .collect();
            effect_of(&path) == Some(Effect::Nothing)
        }
    };
    let FnHeader {
        is_const: _,
        is_async,
        is_unsafe,
        abi,
    } = header;
    !is_async && !is_unsafe && *abi == Abi::Rust && attributes.iter().all(is_harmless)
}

/// Whether the language itself does nothing in it that can run other code or panic. What it calls and drops are its steps.
fn is_quiet_code(code: &Code) -> bool {
    matches!(code.root, Root::Code(_))
        // Another impl can have its own.
        && !code.is_default
        && code.unread.is_empty()
        && code.in_one.is_empty()
        && code.left_out.is_empty()
        && code.attributes.iter().all(|own| !own.is_open)
        && code.exprs.iter().all(|(_, expr)| is_quiet_expr(code, expr))
        && code.blocks.iter().all(|(_, own)| own.items.is_empty())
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
        // How often, nobody asks.
        | Expr::Loop { .. }
        | Expr::While { .. }
        | Expr::For(_)
        | Expr::Break { .. }
        | Expr::Continue { .. }
        // What these run is among the steps.
        | Expr::Call(_)
        | Expr::MethodCall(_) => true,
        Expr::Macro(id) => !matches!(code[*id].made, Expanded::Not(_)),
        Expr::Block(kind, _) => match kind {
            BlockKind::Plain | BlockKind::Labeled(_) => true,
            // Nobody has judged yet what stands on the word of an author.
            BlockKind::Unsafe | BlockKind::Const | BlockKind::Async { .. } | BlockKind::Try => false,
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
        // Its code is among the expressions, and counts here, where it is made.
        Expr::Closure(own) => !own.is_async,
        Expr::Repeat { .. }
        | Expr::Range { .. }
        | Expr::Yield(_)
        | Expr::Underscore
        | Expr::Unread => false,
    }
}

/// The steps with the parameters and functions of the record. `None` if one has something that no record keeps.
fn as_recorded(
    impls: &Impls<'_>,
    items: &HashMap<BodyOwnerId, StdItem>,
    (owner, item): (BodyOwnerId, StdItem),
    steps: Vec<CodeStep>,
) -> Result<Option<Vec<Step>>, SynParserError> {
    let owner = match owner {
        BodyOwnerId::Function(id) => CodeOwner::Function(id),
        BodyOwnerId::Method(id) => CodeOwner::Method(id),
        BodyOwnerId::Const(_)
        | BodyOwnerId::AssocConst(_)
        | BodyOwnerId::Static(_)
        | BodyOwnerId::Macro(_) => return Ok(None),
    };
    let Some((named, hidden)) = impls.params_in(owner)? else {
        return Ok(None);
    };
    let recorded = impls.scheme(SchemeOf::Std(item))?;
    if named.len() + hidden.len() != recorded.params.len() {
        return Ok(None);
    }
    let names = Names {
        named: &named,
        recorded: &recorded.params,
        hidden: &hidden,
    };
    let mut found = Vec::new();
    for step in steps {
        let is_given = matches!(step, CodeStep::DropGiven(_));
        let made = match step {
            CodeStep::Call(scheme, args) => {
                let item = match scheme.of {
                    SchemeOf::Std(item) => Some(item),
                    SchemeOf::Function(id) => items.get(&BodyOwnerId::Function(id)).copied(),
                    SchemeOf::Assoc(AssocId::Method(id)) => {
                        items.get(&BodyOwnerId::Method(id)).copied()
                    }
                    SchemeOf::Assoc(AssocId::Const(_)) => None,
                };
                item.zip(names.args(args))
                    .map(|(item, args)| vec![Step::Call(item, args)])
            }
            CodeStep::Operator(item, args) => {
                names.args(args).map(|args| vec![Step::Call(item, args)])
            }
            // What a value of code runs is counted where the code stands: a function that was named there, or a closure
            // made there.
            CodeStep::Value(ty) if is_code(&ty) => Some(Vec::new()),
            // A named function holds nothing. A closure holds what it took from around it, and drops it wherever it is
            // dropped: one step for each type that it holds. `drops_in` has the same rule for a closure of the caller
            // (`Ty::Code(own) => next.extend(own.held())`).
            CodeStep::Drop(ty) | CodeStep::DropGiven(ty) if is_closure(&ty) => {
                let Ty::Code(own) = &ty else {
                    unreachable!("it is a closure")
                };
                let held = match names.held(own) {
                    Some(held) => held,
                    None => return Ok(None),
                };
                Some(
                    StepArg::held_types(&held)
                        .into_iter()
                        .map(|ty| match is_given {
                            true => Step::DropGiven(ty),
                            false => Step::Drop(ty),
                        })
                        .collect(),
                )
            }
            CodeStep::Drop(ty) | CodeStep::DropGiven(ty) if is_code(&ty) => Some(Vec::new()),
            CodeStep::Value(ty) => names.ty(&ty).map(|ty| vec![Step::Value(ty)]),
            CodeStep::Drop(ty) => names.ty(&ty).map(|ty| vec![Step::Drop(ty)]),
            CodeStep::DropGiven(ty) => names.ty(&ty).map(|ty| vec![Step::DropGiven(ty)]),
        };
        let Some(made) = made else {
            return Ok(None);
        };
        for step in made {
            if !found.contains(&step) {
                found.push(step);
            }
        }
    }
    Ok(Some(found))
}

/// Whether the code of a value of this type counts where it is made or named: a function or a closure. See [`Step::Value`].
fn is_code(ty: &Ty) -> bool {
    match ty {
        Ty::Code(own) => matches!(own.id.of, CodeOf::Function { .. } | CodeOf::Closure),
        _ => false,
    }
}

/// Whether a value of this type is a closure that this code makes.
fn is_closure(ty: &Ty) -> bool {
    matches!(ty, Ty::Code(own) if own.id.of == CodeOf::Closure)
}

/// How the record calls the parameters of a function.
struct Names<'s> {
    named: &'s [Arg],
    /// First those with a name.
    recorded: &'s [Arg],
    /// Each `impl Shape` of its parameters, as its code has them.
    hidden: &'s [Ty],
}

impl Names<'_> {
    fn args(&self, args: Vec<Arg>) -> Option<Vec<StepArg>> {
        args.into_iter().map(|arg| self.arg(arg)).collect()
    }

    fn arg(&self, arg: Arg) -> Option<StepArg> {
        match arg {
            // A closure that this code makes and hands on: what it holds is asked of whoever drops it.
            Arg::Type(Ty::Code(own)) => match own.id.of {
                CodeOf::Closure => self.held(&own).map(StepArg::Closure),
                CodeOf::Function { .. } => Some(StepArg::Function),
                // An `async` block keeps more than what it takes from around it, and is not read.
                CodeOf::Async { .. } => None,
            },
            Arg::Type(ty) => self.ty(&ty).map(|ty| StepArg::Is(Arg::Type(ty))),
            Arg::Const(value) => {
                let value = value.replace(&|leaf| self.param(&leaf));
                let is_lost = matches!(value, Const::Param(ParamKey::Own(_)) | Const::Var(_));
                (!is_lost).then_some(StepArg::Is(Arg::Const(value)))
            }
            Arg::Open(_) => None,
        }
    }

    /// What a closure of this code holds, each part as an argument. `None` if a part is not known.
    fn held(&self, own: &CodeTy) -> Option<Vec<StepArg>> {
        let Ty::Tuple(parts) = own.held()? else {
            unreachable!("a closure holds a tuple")
        };
        let parts = parts.iter().cloned().map(|part| self.arg(Arg::Type(part)));
        parts.collect()
    }

    fn param(&self, leaf: &Leaf<'_>) -> Option<Arg> {
        put_for(self.named, self.recorded, leaf)
    }

    fn ty(&self, ty: &Ty) -> Option<Ty> {
        let ty = self.with_hidden(ty).replace(&|leaf| self.param(&leaf));
        let is_lost = Cell::new(false);
        ty.replace(&|leaf| {
            match leaf {
                Leaf::Param(ParamKey::Own(_)) | Leaf::Var(_) | Leaf::ConstVar(_) => {
                    is_lost.set(true);
                }
                Leaf::Param(ParamKey::Std(_) | ParamKey::SelfOf(_) | ParamKey::Object) => {}
            }
            None
        });
        let has_other = ty.any(&mut |part| {
            matches!(
                part,
                Ty::Item(TypeKey::Own(_), _)
                    | Ty::Outside { .. }
                    | Ty::Opaque(..)
                    | Ty::Code(_)
                    | Ty::Open(_)
            )
        });
        (!is_lost.get() && !has_other).then_some(ty)
    }

    fn with_hidden(&self, ty: &Ty) -> Ty {
        if let Ty::Opaque(id, _) = ty {
            let is_it = |own: &Ty| matches!(own, Ty::Opaque(own, _) if own == id);
            let at = self.hidden.iter().position(is_it);
            let params = &self.recorded[self.named.len()..];
            if let Some(Arg::Type(param)) = at.map(|at| &params[at]) {
                return param.clone();
            }
        }
        ty.each(&|part| self.with_hidden(part))
    }
}
