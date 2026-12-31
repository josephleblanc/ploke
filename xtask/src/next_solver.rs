//! A trial: rustc's newer trait solver (`rustc_next_trait_solver`) on what ploke knows of a program. Nothing else uses it.
//!
//! `cargo xtask compare-solvers <name-version>..` asks it the questions of `compare-rustc --inside` in place of ploke's own
//! solver, and rustc judges the answers in the same way. The solver only knows traits; [`types`] are the types it works
//! with, [`interner`] tells it about the program, [`infer`] keeps the unknowns, and [`program`] is ploke's side.

mod infer;
mod interner;
mod program;
mod types;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rustc_next_trait_solver::canonical::instantiate_canonical_state;
use rustc_next_trait_solver::solve::{HasChanged, SolverDelegateEvalExt as _};
use rustc_type_ir::inherent::{IntoKind, SliceLike, Ty as _};
use rustc_type_ir::predicates::Predicate;
use rustc_type_ir::solve::inspect::{Probe, ProbeKind, ProbeStep};
use rustc_type_ir::solve::{Certainty, Goal, MaybeCause};
use rustc_type_ir::{
    self as ty, ClauseKind, Const, ConstKind, InferCtxtLike as _, IsRigid, Mutability,
    PredicateKind, TyKind, TypeFoldable, TypeFolder, TypeSuperFoldable, TypeVisitableExt as _,
    UniverseIndex, Upcast as _,
};
use syn_parser::error::SynParserError;
use syn_parser::resolve::impls::{self as ploke, Arg, Impls, ParamKey};

use infer::Solver;
use interner::Cx;
use program::{Program, TypeName};
use types::*;

use crate::compare_rustc;
use crate::error::XtaskError;

static IS_ON: AtomicBool = AtomicBool::new(false);

/// Whether the questions go to this solver.
pub fn is_on() -> bool {
    IS_ON.load(Ordering::Relaxed)
}

pub fn run(args: Vec<String>) -> Result<(), XtaskError> {
    IS_ON.store(true, Ordering::Relaxed);
    let flags = ["--whole-std", "--inside"].map(str::to_string);
    compare_rustc::run(flags.into_iter().chain(args).collect())
}

pub enum Said {
    Yes,
    No,
    /// With the cause, from the goals that the solver looked at.
    Open(String),
}

pub enum Value {
    Is(ploke::Ty),
    /// The type does not have the trait.
    Lacks,
    Open(String),
}

/// The time of one question.
#[derive(Debug, Clone, Copy, Default)]
pub struct Times {
    pub translate: Duration,
    pub solve: Duration,
}

pub struct Newer {
    program: &'static Program,
    /// The time to translate the whole program.
    pub made_in: Duration,
}

/// A goal has at most this many nested ones on the way to its cause.
const DEPTH: usize = 24;

impl Newer {
    /// Without the types whose name starts with `skip`: they are the questions.
    pub fn new(impls: &Impls<'_>, skip: &str) -> Result<Self, SynParserError> {
        let mut view = impls.program()?;
        view.types.retain(|of| !of.path.starts_with(skip));
        let start = Instant::now();
        let program = Program::new(&view, &|doubt| impls.reason(doubt));
        let made_in = start.elapsed();
        Ok(Self { program, made_in })
    }

    pub fn forget(&self) {
        Cx.forget();
    }

    /// What had no translation, with how often.
    pub fn lost(&self) -> Vec<String> {
        let lost = self.program.lost.borrow();
        let mut lines: Vec<_> = lost.iter().map(|(of, n)| format!("{n}\t{of}")).collect();
        lines.sort();
        lines
    }

    pub fn holds(
        &self,
        params: &[ParamKey],
        known: &[ploke::Goal],
        goals: &[ploke::Goal],
    ) -> (Said, Times) {
        let start = Instant::now();
        let place = self.program.within(params);
        let env = place.env(known);
        let clauses = place.clauses(goals);
        let translate = start.elapsed();
        let start = Instant::now();
        let said = self.twice(|| {
            let env = normal_env(env);
            let mut whole = Said::Yes;
            for clause in clauses.iter() {
                match ask(&Solver::new(), env, clause.upcast(Cx)) {
                    Said::Yes => {}
                    Said::No => return Said::No,
                    open => whole = open,
                }
            }
            whole
        });
        let solve = start.elapsed();
        (said, Times { translate, solve })
    }

    /// The value of an associated type.
    pub fn value(
        &self,
        params: &[ParamKey],
        known: &[ploke::Goal],
        of: &ploke::Ty,
    ) -> (Value, Times) {
        let start = Instant::now();
        let place = self.program.within(params);
        let env = place.env(known);
        let of = place.ty(of);
        let mut translate = start.elapsed();
        let start = Instant::now();
        let mut found = None;
        let said = self.twice(|| {
            let mut normal = Normal {
                solver: &Solver::new(),
                env: normal_env(env),
                failed: None,
                depth: 0,
            };
            let ty = of.fold_with(&mut normal);
            found = Some(ty);
            normal.failed.unwrap_or(Said::Yes)
        });
        let solve = start.elapsed();
        let start = Instant::now();
        let value = match (said, found) {
            (Said::Yes, Some(ty)) => match self.back(params, ty) {
                Some(ty) => Value::Is(ty),
                None => Value::Open("a part that has no name in ploke".to_string()),
            },
            (Said::Open(cause), _) => Value::Open(cause),
            _ => Value::Lacks,
        };
        translate += start.elapsed();
        (value, Times { translate, solve })
    }

    /// Only a no can change by an impl that was not read, so it is asked again with those that can exist.
    fn twice(&self, mut ask: impl FnMut() -> Said) -> Said {
        let first = ask();
        if let Said::Yes = first {
            return first;
        }
        self.program.has_hidden.set(true);
        let second = ask();
        self.program.has_hidden.set(false);
        second
    }

    fn back(&self, params: &[ParamKey], ty: Ty) -> Option<ploke::Ty> {
        let inner = |ty: Ty| self.back(params, ty).map(Box::new);
        let args_of = |args: List<GenericArg>| -> Option<Vec<Arg>> {
            args.iter()
                .map(|arg| {
                    Some(match arg {
                        GenericArg::Type(ty) => Arg::Type(self.back(params, ty)?),
                        GenericArg::Const(value) => Arg::Const(self.const_back(params, value)?),
                        GenericArg::Region(_) => return None,
                    })
                })
                .collect()
        };
        let trait_ref = |def: Def, args: List<GenericArg>| {
            Some(ploke::TraitRef {
                key: self.program.trait_of(def).key.clone(),
                args: args_of(args)?,
            })
        };
        Some(match ty.kind() {
            TyKind::Bool => ploke::Ty::Builtin("bool"),
            TyKind::Char => ploke::Ty::Builtin("char"),
            TyKind::Str => ploke::Ty::Builtin("str"),
            TyKind::Int(of) => ploke::Ty::Builtin(of.name_str()),
            TyKind::Uint(of) => ploke::Ty::Builtin(of.name_str()),
            TyKind::Float(of) => ploke::Ty::Builtin(of.name_str()),
            TyKind::Never => ploke::Ty::Never,
            TyKind::Adt(of, args) => match &of.0.name {
                TypeName::Known(key) => ploke::Ty::Item(*key, args_of(args)?),
                TypeName::Outside(path) => ploke::Ty::Outside {
                    path: path.clone(),
                    args: args_of(args)?,
                },
                TypeName::Open(..) => return None,
            },
            TyKind::Ref(_, ty, change) => {
                ploke::Ty::Reference(change == Mutability::Mut, inner(ty)?)
            }
            TyKind::RawPtr(ty, change) => ploke::Ty::Pointer(change == Mutability::Mut, inner(ty)?),
            TyKind::Slice(ty) => ploke::Ty::Slice(inner(ty)?),
            TyKind::Array(ty, len) => ploke::Ty::Array(inner(ty)?, self.const_back(params, len)?),
            TyKind::Tuple(parts) => {
                let parts = parts.iter().map(|part| self.back(params, part));
                ploke::Ty::Tuple(parts.collect::<Option<_>>()?)
            }
            TyKind::Param(at) => ploke::Ty::Param(params.get(at.0 as usize)?.clone()),
            TyKind::Alias(_, alias) => match alias.kind {
                ty::AliasTyKind::Projection { def_id } => {
                    let Def::Assoc(_, at) = def_id else {
                        return None;
                    };
                    let (own, rest) = alias.args.0.split_first()?;
                    let GenericArg::Type(own) = *own else {
                        return None;
                    };
                    let name = self.program.trait_of(def_id).assoc.borrow()[at as usize]
                        .name
                        .clone();
                    ploke::Ty::Assoc(Box::new(ploke::AssocOf {
                        subject: self.back(params, own)?,
                        of_trait: trait_ref(def_id, list(rest))?,
                        name,
                    }))
                }
                _ => return None,
            },
            TyKind::FnPtr(parts, header) => {
                let parts = parts.skip_binder().inputs_and_output;
                let (output, inputs) = parts.0.split_last()?;
                let abi = header.fn_sig_kind.abi().as_str();
                let inputs = inputs.iter().map(|part| self.back(params, *part));
                ploke::Ty::Function {
                    parameters: inputs.collect::<Option<_>>()?,
                    output: inner(*output)?,
                    is_unsafe: !header.fn_sig_kind.is_safe(),
                    is_variadic: header.fn_sig_kind.c_variadic(),
                    abi: (abi != "Rust").then(|| abi.to_string()),
                }
            }
            TyKind::Dynamic(bounds, _) => {
                let object = || ploke::Ty::Param(ParamKey::Object);
                let goals = bounds.iter().map(|bound| {
                    Some(match bound.skip_binder() {
                        ty::ExistentialPredicate::Trait(of) => {
                            ploke::Goal::Has(object(), trait_ref(of.def_id, of.args)?)
                        }
                        ty::ExistentialPredicate::AutoTrait(def) => {
                            ploke::Goal::Has(object(), trait_ref(def, List::default())?)
                        }
                        ty::ExistentialPredicate::Projection(of) => {
                            let Def::Assoc(_, at) = of.def_id else {
                                return None;
                            };
                            let assoc = self.program.trait_of(of.def_id).assoc.borrow();
                            let name = assoc[at as usize].name.clone();
                            let GenericArg::Type(value) = of.term.into() else {
                                return None;
                            };
                            let of = ploke::AssocOf {
                                subject: object(),
                                of_trait: trait_ref(of.def_id, of.args)?,
                                name,
                            };
                            ploke::Goal::Equal(of, self.back(params, value)?)
                        }
                    })
                });
                ploke::Ty::Object(goals.collect::<Option<_>>()?)
            }
            _ => return None,
        })
    }

    fn const_back(&self, params: &[ParamKey], value: Const<Cx>) -> Option<ploke::Const> {
        Some(match value.kind() {
            ConstKind::Param(at) => ploke::Const::Param(params.get(at.0 as usize)?.clone()),
            ConstKind::Value(value) => ploke::Const::Written(value.to_string()),
            _ => return None,
        })
    }
}

/// The bounds with each associated type in them looked up, as the solver expects it.
fn normal_env(env: Env) -> Env {
    if !env.0.has_non_rigid_aliases() {
        return env;
    }
    let mut normal = Normal {
        solver: &Solver::new(),
        env,
        failed: None,
        depth: 0,
    };
    Env(env.0.super_fold_with(&mut normal))
}

/// Looks up each associated type in a value.
struct Normal<'s> {
    solver: &'s Solver,
    env: Env,
    /// The first that has no value.
    failed: Option<Said>,
    depth: usize,
}

impl TypeFolder<Cx> for Normal<'_> {
    fn cx(&self) -> Cx {
        Cx
    }
    fn fold_ty(&mut self, ty: Ty) -> Ty {
        if !ty.has_non_rigid_aliases() {
            return ty;
        }
        let ty = ty.super_fold_with(self);
        let TyKind::Alias(IsRigid::No, alias) = ty.kind() else {
            return ty;
        };
        let ty::AliasTyKind::Projection { .. } = alias.kind else {
            return Ty::new_alias(Cx, IsRigid::Yes, alias);
        };
        let value = self.solver.next_ty_infer();
        let clause = ty::ProjectionClause {
            projection_term: alias.into(),
            term: value.into(),
        };
        let said = ask(self.solver, self.env, clause.upcast(Cx));
        let value = self.solver.deeply_resolve_ignoring_regions(value);
        match said {
            Said::Yes if !value.has_infer() => {
                if self.depth > DEPTH {
                    self.failed
                        .get_or_insert(Said::Open("too deep".to_string()));
                    return value;
                }
                self.depth += 1;
                let value = value.fold_with(self);
                self.depth -= 1;
                value
            }
            said => {
                let said = match said {
                    Said::Yes => Said::Open("a value that is not known".to_string()),
                    said => said,
                };
                self.failed.get_or_insert(said);
                Ty::new_alias(Cx, IsRigid::Yes, alias)
            }
        }
    }
}

/// Asks until nothing changes any more.
fn ask(solver: &Solver, env: Env, predicate: Predicate<Cx>) -> Said {
    let goal = Goal::new(Cx, env, predicate);
    loop {
        match solver.evaluate_root_goal(goal, Nothing, None) {
            Err(_) => return Said::No,
            Ok(found) => match (found.certainty, found.has_changed) {
                (Certainty::Yes, _) => return Said::Yes,
                (Certainty::Maybe { .. }, HasChanged::Yes) => {}
                (Certainty::Maybe(info), HasChanged::No) => {
                    let cause = solver.probe(|| cause_of(solver, goal, 0));
                    return Said::Open(cause.unwrap_or_else(|| match info.cause {
                        MaybeCause::Ambiguity => "several answers".to_string(),
                        MaybeCause::Overflow { .. } => "too deep".to_string(),
                    }));
                }
            },
        }
    }
}

/// Which goal has no answer, from the steps that the solver writes down: the clause of the first impl that was not read.
fn cause_of(solver: &Solver, goal: Goal<Cx, Predicate<Cx>>, depth: usize) -> Option<String> {
    if let PredicateKind::Clause(ClauseKind::UnstableFeature(why)) =
        goal.predicate.kind().skip_binder()
    {
        return Some(why.0.to_string());
    }
    if let PredicateKind::Clause(ClauseKind::Projection(of)) = goal.predicate.kind().skip_binder()
        && let ty::AliasTermKind::AnonConst { .. } = of.projection_term.kind
    {
        return Some("the value of a constant".to_string());
    }
    if depth == DEPTH {
        return None;
    }
    let (_, seen) = solver.evaluate_root_goal_for_proof_tree(goal, Nothing);
    let is_open = |result: &Result<ty::solve::CanonicalResponse<Cx>, _>| matches!(result, Ok(found) if !matches!(found.value.certainty, Certainty::Yes));
    if !is_open(&seen.result) {
        return None;
    }
    let mut nested = Vec::new();
    collect(&seen.final_revision, &mut nested);
    let found = nested.into_iter().find_map(|steps| {
        solver.probe(|| {
            let mut values = seen.orig_values.clone();
            let goals: Vec<_> = steps
                .into_iter()
                .map(|state| {
                    let root = UniverseIndex::ROOT;
                    instantiate_canonical_state(solver, Nothing, root, &mut values, state)
                })
                .collect();
            let goals = goals.into_iter();
            goals
                .filter_map(|goal| cause_of(solver, goal, depth + 1))
                .next()
        })
    });
    // If several impls fit, the steps to a value do not say what those of the trait do.
    found.or_else(|| match goal.predicate.kind().skip_binder() {
        PredicateKind::Clause(ClauseKind::Projection(of))
            if matches!(
                of.projection_term.kind,
                ty::AliasTermKind::ProjectionTy { .. }
            ) =>
        {
            let of = of.projection_term.trait_ref(Cx);
            cause_of(solver, goal.with(Cx, of), depth + 1)
        }
        _ => None,
    })
}

type Step = ty::solve::inspect::CanonicalState<Cx, Goal<Cx, Predicate<Cx>>>;

/// The goals of each way that the solver tried and that did not fail.
fn collect(probe: &Probe<Cx>, found: &mut Vec<Vec<Step>>) {
    if let ProbeKind::TraitCandidate { result: Err(_), .. } = probe.kind {
        return;
    }
    let mut own = Vec::new();
    for step in &probe.steps {
        match step {
            ProbeStep::AddGoal(_, goal) => own.push(*goal),
            ProbeStep::NestedProbe(inner) => collect(inner, found),
            _ => {}
        }
    }
    if !own.is_empty() {
        found.push(own);
    }
}

/// The names of the parameters of a question, without lifetimes.
pub fn params_of(params: &[syn_parser::parser::types::GenericParamNode]) -> Vec<ParamKey> {
    use syn_parser::parser::types::GenericParamKind;
    let params = params
        .iter()
        .filter(|param| !matches!(param.kind, GenericParamKind::Lifetime { .. }));
    params.map(|param| ParamKey::Own(param.id)).collect()
}
