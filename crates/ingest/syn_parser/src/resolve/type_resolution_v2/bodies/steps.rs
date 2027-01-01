//! What a piece of code does, with the types as its author sees them: for the code of `std`, which other packages use with types
//! of their own (`design-std-bodies.md`).

use std::collections::HashMap;
use std::sync::Arc;

use ploke_core::Answer;

use super::super::super::impls::{Arg, Impls, Part, Scheme, StdItem, Ty};
use super::types::{Handed, HandedAt, Typed, What};
use super::*;
use crate::parser::bodies::{BodyPlace, UseKind};
use crate::parser::code::{MethodCallId, PathId};

/// Something that code does. Which function runs, only the types say that it is used with.
#[derive(Debug, Clone)]
pub(in crate::resolve) enum CodeStep {
    /// Calls this function or names it as a value, with these for the parameters of its scheme.
    Call(Arc<Scheme>, Vec<Arg>),
    /// An operator: this method of a trait, with `Self` and the arguments of the trait.
    Operator(StdItem, Vec<Arg>),
    /// Calls a value of this type.
    Value(Ty),
    /// Can drop a value of this type.
    Drop(Ty),
    /// The same for one that the caller gets: see [`CodeValues::given`].
    DropGiven(Ty),
}

/// Where the walk has the uses of paths and methods.
pub(super) struct Places<'w> {
    pub(super) paths: &'w HashMap<PathId, usize>,
    pub(super) methods: &'w HashMap<MethodCallId, usize>,
}

impl Places<'_> {
    pub(super) fn of(&self, at: HandedAt) -> Option<usize> {
        match at {
            HandedAt::Path(id) => self.paths.get(&id).copied(),
            HandedAt::Method(id) => self.methods.get(&id).copied(),
        }
    }
}

/// All that the code does, in no order. `None` if anything in it is not known. What the language itself does, such as
/// arithmetic that panics, is not listed: the kinds of expressions say that.
pub(super) fn steps_of(
    impls: &Impls<'_>,
    uses: &[CodeUse<'_>],
    typed: &Typed<'_>,
    places: &Places<'_>,
) -> Option<Vec<CodeStep>> {
    // Code behind a `dyn` is that of any type.
    if typed.types.fault().is_some() || typed.types.erased().next().is_some() {
        return None;
    }
    let mut values: HashMap<BodyPlace, Ty> = HashMap::new();
    for (place, call) in typed.types.value_calls() {
        let call = call.ok().filter(|call| call.method.is_none())?;
        // What a macro makes can stand at one place twice.
        if values.insert(place, call.by).is_some() {
            return None;
        }
    }
    let mut handed: HashMap<usize, &Handed<'_>> = HashMap::new();
    for own in &typed.handed {
        handed.insert(places.of(own.at)?, own);
    }
    let mut steps = Vec::new();
    for (at, own) in uses.iter().enumerate() {
        match own.kind {
            // What a type is called says nothing about what runs.
            UseKind::Type => {}
            // What these run comes with the types, and the code of a macro is among the expressions.
            UseKind::Operator | UseKind::Deref | UseKind::Drop | UseKind::MacroCall => {}
            UseKind::Impl => return None,
            UseKind::Literal | UseKind::Pattern => {
                if !matches!(own.leads, Answer::All(_)) {
                    return None;
                }
            }
            UseKind::Call | UseKind::Value | UseKind::MethodCall => match &own.leads {
                Answer::All(leads) => match &leads[..] {
                    [lead] if is_constructor(impls, &lead.to) => {}
                    [
                        Lead {
                            how: How::Quiet, ..
                        },
                    ] => {}
                    [_] => steps.push(call_of(typed, handed.get(&at)?)?),
                    _ => return None,
                },
                Answer::AtLeast(some) => {
                    let is_value = own.kind == UseKind::Call
                        && some.found.is_empty()
                        && some.gaps() == [BodyCause::OfValue];
                    let by = is_value.then(|| values.remove(&own.place))??;
                    steps.push(CodeStep::Value(by));
                }
            },
        }
    }
    if !values.is_empty() {
        return None;
    }
    for own in &typed.unwritten {
        let methods = match (own.what, &own.runs) {
            (What::Drop, _) => continue,
            (What::Operator(_) | What::Deref, Answer::All(methods)) if !own.is_choice => methods,
            (What::Operator(_) | What::Deref, _) => return None,
        };
        for method in methods {
            let (item, of_trait) = (method.of_std?, method.of_trait.as_ref()?);
            let args = [Arg::Type(method.on.clone())].into_iter();
            let args = args.chain(of_trait.args.iter().cloned()).collect();
            steps.push(CodeStep::Operator(item, args));
        }
    }
    for (ty, is_given) in &typed.dropped {
        let [Answer::All(Arg::Type(ty))] = &typed.types.answers(&[Part::Type(*ty)])[..] else {
            return None;
        };
        steps.push(match is_given {
            true => CodeStep::DropGiven(ty.clone()),
            false => CodeStep::Drop(ty.clone()),
        });
    }
    Some(steps)
}

fn call_of(typed: &Typed<'_>, own: &Handed<'_>) -> Option<CodeStep> {
    let args = typed.types.answers(&own.args);
    let args = args.into_iter().map(|arg| match arg {
        Answer::All(arg) => Some(arg),
        Answer::AtLeast(_) => None,
    });
    Some(CodeStep::Call(
        own.scheme.clone(),
        args.collect::<Option<_>>()?,
    ))
}

fn is_constructor(impls: &Impls<'_>, to: &LeadTo) -> bool {
    match to {
        LeadTo::Item(id) => matches!(id, BodyTargetId::Variant(_) | BodyTargetId::Struct(_)),
        // `Some` of the prelude, or `core::option::Option::Some`
        LeadTo::Outside(path) => impls.variant_of_std(path, Vec::new()).is_some(),
        LeadTo::Elsewhere(_) | LeadTo::InCode | LeadTo::Foreign(_) => false,
    }
}
