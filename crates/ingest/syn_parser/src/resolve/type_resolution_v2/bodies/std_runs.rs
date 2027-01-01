//! For code of the standard library itself: what one function of it runs, as `impls/std_runs.rs` has it. Its own questions, such
//! as `T::cmp`, are answered where it is called.

use super::{
    BodyCause, CodeUse,
    names::Scope,
    types::{CodeTypes, TypeGap, Unwritten},
};
use crate::error::SynParserError;
use crate::parser::bodies::UseKind;
use crate::parser::code::{Expr, Literal, Pat};
use crate::resolve::impls::{Impls, StdRun, Ty};
use ploke_core::Answer;

#[derive(Debug, Clone, Default)]
pub struct StdRuns {
    pub runs: Vec<StdRun>,
    /// Why there can be more, in words.
    pub gaps: Vec<String>,
}

/// A name that leads nowhere can be that of a function.
fn can_run(kind: UseKind) -> bool {
    match kind {
        UseKind::Call | UseKind::MethodCall | UseKind::MacroCall | UseKind::Value => true,
        // They come with their types.
        UseKind::Operator | UseKind::Deref | UseKind::Drop => false,
        UseKind::Literal | UseKind::Pattern | UseKind::Type | UseKind::Impl => false,
    }
}

impl StdRuns {
    /// `uses` are those with a name.
    pub(super) fn of(
        (impls, scope): (&Impls<'_>, &Scope<'_, '_, '_, '_>),
        (types, unwritten): (&CodeTypes, &[Unwritten]),
        uses: &[CodeUse<'_>],
    ) -> Result<Self, SynParserError> {
        let mut all = Self::default();
        for one in uses.iter().filter(|one| can_run(one.kind)) {
            if let Answer::AtLeast(some) = &one.leads {
                let causes = some.gaps().iter();
                let causes = causes.filter(|cause| **cause != BodyCause::OfValue);
                let name = one.path.join("::");
                all.gaps
                    .extend(causes.map(|cause| format!("{} `{name}`", text(cause))));
            }
        }
        let unwritten = unwritten.iter().map(|own| &own.runs);
        let handed = types.handed().iter();
        let handed = handed.flat_map(|(_, given)| {
            let drops = given.drops.iter().map(|drops| &**drops);
            std::iter::once(&*given.runs).chain(drops)
        });
        for runs in unwritten.chain(handed) {
            let (methods, doubts) = match runs {
                Answer::All(methods) => (methods, &[][..]),
                Answer::AtLeast(some) => (&some.found, some.gaps()),
            };
            let (runs, doubts) = impls.std_runs(methods.iter(), doubts.iter());
            all.runs.extend(runs);
            all.gaps
                .extend(scope.causes(&doubts, types.gaps()).iter().map(text));
        }
        all.add_values(impls, types);
        let is_closed = |(_, expr): (_, &Expr)| {
            let Expr::Range {
                start,
                end,
                has_end,
            } = expr
            else {
                return false;
            };
            *has_end && start.is_some() && end.is_some()
        };
        if scope.code.exprs.iter().any(is_closed) {
            match impls.step_of_range() {
                Some(run) => all.runs.push(run),
                None => all.gaps.push("RangeInclusive::new".to_string()),
            }
        }
        let is_text = |(_, pat): (_, &Pat)| match pat {
            Pat::Value(value) => matches!(scope.code[*value], Expr::Literal(Literal::Text(_))),
            _ => false,
        };
        if scope.code.pats.iter().any(is_text) {
            match impls.step_of_text() {
                Some(run) => all.runs.push(run),
                None => all.gaps.push("str::eq".to_string()),
            }
        }
        impls.without_answered(&*scope.site()?, &mut all.runs);
        all.runs.sort_by_cached_key(|run| format!("{run:?}"));
        all.runs.dedup();
        all.gaps.sort_unstable();
        all.gaps.dedup();
        Ok(all)
    }

    /// Calls of what a value holds.
    fn add_values(&mut self, impls: &Impls<'_>, types: &CodeTypes) {
        for (_, call) in types.value_calls() {
            match call {
                Ok(call) => match (&call.by, call.method) {
                    // `x.area()` on a `dyn` is a step of the method itself.
                    (_, Some(_)) => {}
                    (Ty::Object(_) | Ty::Function { .. } | Ty::Opaque(..), None) => {
                        self.runs.push(impls.call_behind(&call.by));
                    }
                    // The code stands here, or the function was named here. Else the caller knows it.
                    _ => {}
                },
                Err(gap) => self.gaps.push(gap.label().to_string()),
            }
        }
    }
}

fn text(cause: &BodyCause) -> String {
    match cause {
        BodyCause::Doubt(text) => text.clone(),
        BodyCause::NoType(gap) => match &**gap {
            TypeGap::Doubt(text) => text.clone(),
            gap => gap.label().to_string(),
        },
        cause => cause.label().to_string(),
    }
}
