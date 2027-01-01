//! What an operator, `for`, `?` or `.await` runs, and the type that comes out: `design-runs-of-types.md`.
//!
//! Both come from one impl, so one lookup gives both. It is not that of `x.name()`: rustc asks only for the trait of the
//! operator, whichever traits are in scope, and only for just the type of the left side.

use ploke_core::Answer;

use super::{
    Adjust, AssocId, CodeSite, ImplKey, Impls, VarKind,
    handed::{Running, method_of_std},
    known::{StdItem, StepArg},
    lives::Lives,
    methods::{Method, Runs},
    solve::{AssocValue, By, Choice, Eval, Solver},
    ty::{Arg, AssocOf, Doubt, Goal, Leaf, OpaqueId, ParamKey, TraitKey, TraitRef, Ty, TypeKey},
};
use crate::{
    error::SynParserError,
    parser::code::{MathOp, OrderOp},
};

/// How often `x` can be taken apart by `*`.
const MAX_STEPS: usize = 32;

/// The types for which `std` has an `Index`, and of which `std_items.rs` does not say so. Not asked with a record of `std`.
const INDEXED: [&str; 6] = [
    "collections::VecDeque",
    "collections::HashMap",
    "collections::BTreeMap",
    "ffi::OsString",
    "ffi::CString",
    "ffi::CStr",
];

type Found<T> = Result<T, SynParserError>;

/// Whether a type has some `Index`.
enum HasIndex {
    Yes,
    No,
    /// One that nobody has read can be there, or there are several.
    Perhaps(Vec<Doubt>),
}

/// The type of which `x[i]` takes the `Index`.
struct IndexEnd {
    of: Ty,
    /// Why it is not certain that this type has one. If it has none, it is a type further on.
    doubts: Vec<Doubt>,
}

impl IndexEnd {
    fn certain(of: Ty) -> Self {
        let doubts = Vec::new();
        Self { of, doubts }
    }
}

/// What is done with a value, and the types that it depends on besides that of the value.
#[derive(Debug, Clone, Copy)]
pub enum Operation<'t> {
    Not,
    Neg,
    Math(MathOp, &'t Ty),
    /// `a += b`
    MathAssign(MathOp, &'t Ty),
    /// `==`, or `!=` for `false`.
    Equal(bool, &'t Ty),
    Order(OrderOp, &'t Ty),
    /// `is_written`: the place is changed or borrowed with `&mut`, so that `deref_mut` runs.
    Deref {
        is_written: bool,
    },
    Index {
        at: &'t Ty,
        is_written: bool,
    },
    /// `x?`, and what the code around it gives: a function, closure, `async` block or `try` block.
    Try {
        given: &'t Ty,
    },
    Await,
    /// `for _ in x`
    Each,
}

/// What an operation runs and gives. One can be known without the other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// What is called, and what that can run in turn if it is of `std`: `a != b` calls `ne` of `std`, which calls our `eq`.
    /// Nothing for what the language does itself, such as `1 + 2`.
    pub runs: Answer<Vec<Method>, Doubt>,
    /// What can be dropped in that.
    pub dropped: Vec<Method>,
    /// Open if it is not known.
    pub ty: Answer<Ty, Doubt>,
}

/// A type, and why it is open if it is.
type Given = (Ty, Vec<Doubt>);

/// The method that makes the iterator or future, and the associated types for that and for what it gives.
type Turning = (Named, &'static str, &'static str);
const INTO_ITER: Turning = (("iter::IntoIterator", "into_iter"), "IntoIter", "Item");
const INTO_FUTURE: Turning = (
    ("future::IntoFuture", "into_future"),
    "IntoFuture",
    "Output",
);

impl Outcome {
    fn new(running: Running, (ty, gaps): Given) -> Self {
        Self {
            runs: Answer::new(running.methods, running.gaps),
            dropped: running.dropped.unwrap_or_default(),
            ty: Answer::new(ty, gaps),
        }
    }

    /// Nothing runs.
    fn plain(given: Given) -> Self {
        Self::new(Running::default(), given)
    }

    fn unknown(gap: Doubt) -> Self {
        let mut running = Running::default();
        running.doubt([gap.clone()]);
        Self::new(running, (Ty::Open(None), vec![gap]))
    }
}

/// The path of a trait in `std_items.rs`, and its method.
pub type Named = (&'static str, &'static str);

pub fn math(op: MathOp) -> Named {
    match op {
        MathOp::Add => ("ops::Add", "add"),
        MathOp::Sub => ("ops::Sub", "sub"),
        MathOp::Mul => ("ops::Mul", "mul"),
        MathOp::Div => ("ops::Div", "div"),
        MathOp::Rem => ("ops::Rem", "rem"),
        MathOp::BitXor => ("ops::BitXor", "bitxor"),
        MathOp::BitAnd => ("ops::BitAnd", "bitand"),
        MathOp::BitOr => ("ops::BitOr", "bitor"),
        MathOp::Shl => ("ops::Shl", "shl"),
        MathOp::Shr => ("ops::Shr", "shr"),
    }
}

pub fn math_assign(op: MathOp) -> Named {
    match op {
        MathOp::Add => ("ops::AddAssign", "add_assign"),
        MathOp::Sub => ("ops::SubAssign", "sub_assign"),
        MathOp::Mul => ("ops::MulAssign", "mul_assign"),
        MathOp::Div => ("ops::DivAssign", "div_assign"),
        MathOp::Rem => ("ops::RemAssign", "rem_assign"),
        MathOp::BitXor => ("ops::BitXorAssign", "bitxor_assign"),
        MathOp::BitAnd => ("ops::BitAndAssign", "bitand_assign"),
        MathOp::BitOr => ("ops::BitOrAssign", "bitor_assign"),
        MathOp::Shl => ("ops::ShlAssign", "shl_assign"),
        MathOp::Shr => ("ops::ShrAssign", "shr_assign"),
    }
}

fn order(op: OrderOp) -> Named {
    let name = match op {
        OrderOp::Less => "lt",
        OrderOp::LessEqual => "le",
        OrderOp::Greater => "gt",
        OrderOp::GreaterEqual => "ge",
    };
    ("cmp::PartialOrd", name)
}

/// The types for which operators are part of the language, as in `is_builtin_binop` of rustc.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scalar {
    Int,
    Float,
    Bool,
    Char,
    Pointer,
}

fn scalar(ty: &Ty) -> Option<Scalar> {
    Some(match ty {
        Ty::Builtin("str") => return None,
        Ty::Builtin("bool") => Scalar::Bool,
        Ty::Builtin("char") => Scalar::Char,
        Ty::Builtin(name) if name.starts_with('f') => Scalar::Float,
        Ty::Builtin(_) => Scalar::Int,
        Ty::Pointer(..) | Ty::Function { .. } => Scalar::Pointer,
        _ => return None,
    })
}

/// Whether the language itself does `op` for these two types.
fn is_language(op: MathOp, own: &Ty, other: &Ty) -> bool {
    let (Some(a), Some(b)) = (scalar(own), scalar(other)) else {
        return false;
    };
    match op {
        MathOp::Shl | MathOp::Shr => (a, b) == (Scalar::Int, Scalar::Int),
        MathOp::Add | MathOp::Sub | MathOp::Mul | MathOp::Div | MathOp::Rem => {
            own == other && matches!(a, Scalar::Int | Scalar::Float)
        }
        MathOp::BitXor | MathOp::BitAnd | MathOp::BitOr => {
            own == other && matches!(a, Scalar::Int | Scalar::Bool)
        }
    }
}

/// `ty`, or why it is open. What is still looked for in it stays.
fn given_as(solver: &mut Solver<'_, '_>, ty: &Ty) -> Found<Given> {
    let ty = solver.normal(ty)?;

    let gaps = match &ty {
        Ty::Open(id) => vec![Doubt::Type(*id)],
        // `T::Item` is some type that only the caller knows. `Lamp::Item` is that too if a macro can have the impl.
        Ty::Assoc(of) => match solver.value_of(of)? {
            AssocValue::Unknown(doubts) => doubts,
            AssocValue::None => vec![Doubt::NothingFits],
            AssocValue::Known(_) | AssocValue::Fixed => Vec::new(),
        },
        _ => Vec::new(),
    };
    Ok(match (gaps.is_empty(), &ty) {
        // It is just this unknown.
        (true, _) | (false, Ty::Open(_)) => (ty, gaps),
        (false, _) => (Ty::Open(None), gaps),
    })
}

/// The method with nothing in it that only this question knows.
pub(super) fn without_vars(mut method: Method) -> Method {
    method.output = method.output.without_vars();
    method
}

pub(super) fn opened<T>(answer: Answer<T, Doubt>) -> (T, Vec<Doubt>) {
    match answer {
        Answer::All(found) => (found, Vec::new()),
        Answer::AtLeast(more) => {
            let gaps = more.gaps().to_vec();
            (more.found, gaps)
        }
    }
}

fn borrow_first(running: &mut Running, is_mutable: bool) {
    if let Some(first) = running.methods.first_mut() {
        first.by.push(Adjust::Reference { is_mutable });
    }
}

impl<'a> Impls<'a> {
    /// What `operation` on a value of type `of` runs and gives.
    pub fn operation(
        &self,
        site: &CodeSite<'a>,
        of: &Ty,
        operation: Operation<'_>,
    ) -> Found<Outcome> {
        let mut solver = Solver::new(self, site.known());
        solver.is_in_code = true;
        let Outcome { runs, dropped, ty } = self.operation_in(&mut solver, of, operation)?;
        let (methods, gaps) = opened(runs);
        let methods = methods.into_iter().map(without_vars).collect();
        let runs = self.as_far_as_known(Answer::new(methods, gaps));
        let (ty, mut gaps) = opened(ty);
        if let (Ty::Var(_), []) = (&ty, &gaps[..]) {
            gaps.push(Doubt::Type(None));
        }
        let ty = self.as_far_as_known(Answer::new(ty.without_vars(), gaps));
        Ok(Outcome { runs, dropped, ty })
    }

    /// The same among the unknowns of `solver`, which can be in `of` and in what comes out. What the operation says of them
    /// holds from then on. `of` is not an unknown itself.
    pub(super) fn operation_in(
        &self,
        solver: &mut Solver<'_, 'a>,
        of: &Ty,
        operation: Operation<'_>,
    ) -> Found<Outcome> {
        let of = &solver.normal(of)?;

        if let Ty::Open(id) = of {
            return Ok(Outcome::unknown(Doubt::Type(*id)));
        }
        let own = (of.clone(), Vec::new());
        match operation {
            Operation::Not => match scalar(of) {
                Some(Scalar::Int | Scalar::Bool) => Ok(Outcome::plain(own)),
                _ => self.with_output(solver, of, ("ops::Not", "not"), None),
            },
            Operation::Neg => match scalar(of) {
                Some(Scalar::Int | Scalar::Float) => Ok(Outcome::plain(own)),
                _ => self.with_output(solver, of, ("ops::Neg", "neg"), None),
            },
            Operation::Math(op, other) => {
                let other = solver.normal(other)?;
                match is_language(op, of, &other) {
                    true => Ok(Outcome::plain(own)),
                    false => self.with_output(solver, of, math(op), Some(&other)),
                }
            }
            Operation::MathAssign(op, other) => {
                let other = solver.normal(other)?;
                let mut running = Running::default();
                if !is_language(op, of, &other) {
                    let _ = self.asked(solver, of, math_assign(op), Some(&other), &mut running)?;
                    borrow_first(&mut running, true);
                }
                Ok(Outcome::new(running, (Ty::unit(), Vec::new())))
            }
            Operation::Equal(is_equal, other) => {
                let name = if is_equal { "eq" } else { "ne" };
                self.compared(solver, of, ("cmp::PartialEq", name), other)
            }
            Operation::Order(op, other) => self.compared(solver, of, order(op), other),
            Operation::Deref { is_written } => self.step(solver, of, is_written),
            Operation::Index { at, is_written } => {
                let at = solver.normal(at)?;
                self.indexed(solver, of, &at, is_written)
            }
            Operation::Try { given } => {
                let given = solver.normal(given)?;
                self.tried(solver, of, &given)
            }
            Operation::Await => self.awaited(solver, of),
            Operation::Each => self.each(solver, of),
        }
    }

    /// What the first `count` of the `*` run that the compiler adds to a value of type `of`, as in `x.f` and `x.go()`. The
    /// end is not passed.
    pub fn derefs(
        &self,
        site: &CodeSite<'a>,
        of: &Ty,
        (count, is_written): (usize, bool),
    ) -> Found<Answer<Vec<Method>, Doubt>> {
        let mut solver = Solver::new(self, site.known());
        let solver = &mut solver;
        let mut running = Running::default();
        let mut of = solver.normal(of)?;
        for _ in 0..count.min(MAX_STEPS) {
            if let Ty::Open(id) = of {
                running.doubt([Doubt::Type(id)]);
                break;
            }
            let Some(step) = self.step_down(solver, &of, is_written)? else {
                break;
            };
            let (methods, gaps) = opened(step.runs);
            running.add(methods);
            running.doubt(gaps);
            (of, _) = opened(step.ty);
        }
        let methods = running.methods.into_iter().map(without_vars).collect();
        Ok(self.as_far_as_known(Answer::new(methods, running.gaps)))
    }

    /// What can be dropped of what a `for` or `.await` makes of a value of type `of`: the iterator and what it gives, or the
    /// future.
    pub fn drops_of_turned(
        &self,
        site: &CodeSite<'a>,
        of: &Ty,
        is_loop: bool,
    ) -> Found<Answer<Vec<Method>, Doubt>> {
        let mut solver = Solver::new(self, site.known());
        let solver = &mut solver;
        let mut running = Running::default();
        for ty in self.types_turned(solver, of, is_loop)? {
            let (methods, gaps) = opened(self.drops_in(solver, &ty)?);
            running.add(methods);
            running.doubt(gaps);
        }
        let methods = running.methods.into_iter().map(without_vars).collect();
        Ok(self.as_far_as_known(Answer::new(methods, running.gaps)))
    }

    /// The types of these values.
    pub fn types_of_turned(&self, site: &CodeSite<'a>, of: &Ty, is_loop: bool) -> Found<Vec<Ty>> {
        let mut solver = Solver::new(self, site.known());
        let types = self.types_turned(&mut solver, of, is_loop)?;
        Ok(types.iter().map(|ty| solver.resolve(ty)).collect())
    }

    fn types_turned(&self, solver: &mut Solver<'_, 'a>, of: &Ty, is_loop: bool) -> Found<Vec<Ty>> {
        let of = solver.normal(of)?;
        let into = if is_loop { INTO_ITER } else { INTO_FUTURE };
        let (_, made, (item, _)) = self.turned(solver, &of, into)?;
        let types = [Some(made), is_loop.then_some(item)];
        Ok(types.into_iter().flatten().collect())
    }

    /// What `x[i]` runs: first each `*` that the compiler adds to `x`, then the `index`.
    pub fn index_runs(
        &self,
        site: &CodeSite<'a>,
        of: &Ty,
        (at, is_written): (&Ty, bool),
    ) -> Found<[Answer<Vec<Method>, Doubt>; 2]> {
        let mut solver = Solver::new(self, site.known());
        solver.is_in_code = true;
        let solver = &mut solver;
        let (of, at) = (solver.normal(of)?, solver.normal(at)?);
        let (steps, end) = self.index_end(solver, &of, &at, is_written)?;
        let own = match end {
            Err(gaps) => Running {
                gaps,
                ..Running::default()
            },
            Ok(IndexEnd {
                of: Ty::Array(..) | Ty::Slice(_),
                ..
            }) if at == Ty::Builtin("usize") => Running::default(),
            Ok(IndexEnd { of, .. }) => {
                let found = self.index_of(solver, &of, &at, is_written, Running::default())?;
                let (methods, gaps) = opened(found.runs);
                Running {
                    methods,
                    gaps,
                    ..Running::default()
                }
            }
        };
        Ok([steps, own].map(|running| {
            let methods = running.methods.into_iter().map(without_vars).collect();
            self.as_far_as_known(Answer::new(methods, running.gaps))
        }))
    }

    /// Whether the trait for changed places is the one that is taken. rustc keeps the other one if there is none, as for the
    /// `*rc` in `*(*rc).pointer = 1` (`convert_place_op_to_mutable`, `rustc_hir_typeck/src/place_op.rs`).
    fn is_taken(&self, solver: &mut Solver<'_, 'a>, of: &Ty, of_trait: &TraitRef) -> Found<bool> {
        let mark = solver.mark();
        let choice = solver.choose(of, of_trait)?;
        solver.undo(mark);
        Ok(!matches!(choice, Choice::No))
    }

    /// What runs where a value of type `from` stands and one of type `to` is needed: `&String` for `&str` runs `deref`.
    pub fn converted(
        &self,
        site: &CodeSite<'a>,
        from: &Ty,
        to: &Ty,
    ) -> Found<Answer<Vec<Method>, Doubt>> {
        let mut solver = Solver::new(self, site.known());
        let runs = self.converted_in(&mut solver, from, to)?;
        let (methods, gaps) = opened(runs);
        let methods = methods.into_iter().map(without_vars).collect();
        Ok(self.as_far_as_known(Answer::new(methods, gaps)))
    }

    /// The same among the unknowns of `solver`.
    pub(super) fn converted_in(
        &self,
        solver: &mut Solver<'_, 'a>,
        from: &Ty,
        to: &Ty,
    ) -> Found<Answer<Vec<Method>, Doubt>> {
        let mut running = Running::default();
        let (from, to) = (solver.normal(from)?, solver.normal(to)?);
        self.convert(solver, &from, &to, &mut running)?;
        Ok(Answer::new(running.methods, running.gaps))
    }

    // ---- Operators ----

    fn compared(
        &self,
        solver: &mut Solver<'_, 'a>,
        of: &Ty,
        named: Named,
        other: &Ty,
    ) -> Found<Outcome> {
        let other = solver.normal(other)?;
        let mut running = Running::default();
        if scalar(of).is_none() || scalar(of) != scalar(&other) {
            let _ = self.asked(solver, of, named, Some(&other), &mut running)?;
            borrow_first(&mut running, false);
        }
        Ok(Outcome::new(running, (Ty::Builtin("bool"), Vec::new())))
    }

    fn with_output(
        &self,
        solver: &mut Solver<'_, 'a>,
        of: &Ty,
        named: Named,
        other: Option<&Ty>,
    ) -> Found<Outcome> {
        let mut running = Running::default();
        let given = match self.asked(solver, of, named, other, &mut running)? {
            Ok(of_trait) => self.given(solver, of, &of_trait, "Output")?,
            Err(doubts) => (Ty::Open(None), doubts),
        };
        Ok(Outcome::new(running, given))
    }

    /// `<ty as of_trait>::name`, or why it is not known.
    fn given(
        &self,
        solver: &mut Solver<'_, 'a>,
        ty: &Ty,
        of_trait: &TraitRef,
        name: &str,
    ) -> Found<Given> {
        let of = AssocOf {
            subject: ty.clone(),
            of_trait: of_trait.clone(),
            name: name.to_string(),
        };
        Ok(match solver.value_of(&of)? {
            AssocValue::Known(value) => given_as(solver, &value)?,
            AssocValue::Fixed => (Ty::Assoc(Box::new(of)), Vec::new()),
            AssocValue::None => (Ty::Open(None), vec![Doubt::NothingFits]),
            AssocValue::Unknown(doubts) => (Ty::Open(None), doubts),
        })
    }

    fn trait_for(&self, path: &str, other: Option<&Ty>, subject: &Ty) -> TraitRef {
        let known = self.links.known;
        let id = known.trait_named(path);
        let args = other.cloned().map(Arg::Type).into_iter().collect();
        TraitRef {
            key: TraitKey::Std(id),
            args: known.trait_args(id, args, subject),
            lives: Lives::NONE,
        }
    }

    /// Adds what the method of the trait runs for `of`. Returns the trait as the impl has it: with the right side that
    /// it asks for, to which `other` is converted. Or else, why that is not known.
    fn asked(
        &self,
        solver: &mut Solver<'_, 'a>,
        of: &Ty,
        named: Named,
        other: Option<&Ty>,
        running: &mut Running,
    ) -> Found<Result<TraitRef, Vec<Doubt>>> {
        let (path, _) = named;
        let exact = self.trait_for(path, other, of);
        let mark = solver.mark();
        let mut doubts = match solver.choose(of, &exact)? {
            Choice::Found { by, more, .. } => {
                self.call(solver, (of, &exact, named), &by, more, running)?;
                return Ok(Ok(exact));
            }
            Choice::No => Vec::new(),
            Choice::Maybe(doubts) => doubts,
        };
        solver.undo(mark);
        // rustc asks with an unknown for the right side. If one impl is left, it says what the right side has to be.
        let mut only = None;
        if let Some(other) = other {
            let Arg::Type(open) = solver.new_var_for(&Arg::Type(Ty::Open(None))) else {
                unreachable!("a type gives a type")
            };
            let any = self.trait_for(path, Some(&open), of);
            let mark = solver.mark();
            let choice = solver.choose(of, &any)?;
            // An impl for another right side, to which `other` is converted, can be missing.
            if let (Choice::Maybe(more), []) = (&choice, &doubts[..]) {
                doubts = more.clone();
            }
            if let Choice::Found { by, more, .. } = choice
                && let wanted = solver.resolve(&open)
                && !matches!(wanted, Ty::Var(_))
            {
                let taken = self.trait_for(path, Some(&wanted), of);
                self.call(solver, (of, &taken, named), &by, more, running)?;
                self.convert(solver, other, &wanted, running)?;
                // Such as a macro that can have made another impl.
                running.doubt(doubts.iter().cloned());
                return Ok(if doubts.is_empty() {
                    Ok(taken)
                } else {
                    Err(doubts)
                });
            }
            solver.undo(mark);
            // The only one that is known, but there can be another.
            if let [id] = self.own_fitting(solver, of, &any)?[..] {
                only = Some((id, any));
            }
        }
        if doubts.is_empty() {
            doubts.push(Doubt::NothingFits);
        }
        // Such a type can be an alias of nearly anything, so nearly every impl is in doubt. The cause is the type.
        let outside = [Some(of), other].into_iter().flatten();
        let outside = outside.filter_map(|ty| match ty {
            Ty::Outside { path, .. } => Some(Doubt::ForeignType(path.clone())),
            _ => None,
        });
        let outside: Vec<_> = outside.collect();
        if !outside.is_empty() {
            doubts = outside;
        }
        let fitting = self.own_fitting(solver, of, &exact)?;
        let only = only.filter(|_| fitting.is_empty());
        let fitting = fitting.into_iter().map(|id| (id, exact.clone()));
        for (id, of_trait) in fitting.chain(only) {
            let by = By::Impl(ImplKey::Own(id));
            self.call(solver, (of, &of_trait, named), &by, Vec::new(), running)?;
        }
        running.doubt(doubts.iter().cloned());
        Ok(Err(doubts))
    }

    /// Adds the method of `of_trait` for `of`, which `by` gives, and what it can run in turn if it is of `std`.
    fn call(
        &self,
        solver: &mut Solver<'_, 'a>,
        (of, of_trait, (path, name)): (&Ty, &TraitRef, Named),
        by: &By,
        more: Vec<Goal>,
        running: &mut Running,
    ) -> Found<()> {
        let mut method = method_of_std(path, name, Runs::Outside);
        let known = self.links.known;
        let id = known.trait_named(path);
        if let Some(at) = known.method(id, name) {
            let (_, _, output) = known.method_with(id, at, &of_trait.args, of);
            (method.output, _) = given_as(solver, &output)?;
            let item = StdItem::OfTrait(id, at as u32);
            if self.reads_source() {
                // The question is kept, and the types of a call answer it: see [`Step`](super::known::Step).
                method.of_std = Some(item);
                method.on = solver.resolve(of);
                method.of_trait = Some(of_trait.replace(&|leaf| solver.known_of(leaf)));
                running.add([method]);
                return Ok(());
            }
            let is_of_std = match by {
                By::Impl(ImplKey::Std(_)) | By::Language => true,
                By::Impl(ImplKey::Own(id)) => self.given_by(*id, name).is_none(),
                By::Bound => false,
            };
            if is_of_std && let Some(ran) = self.read(solver, item, (of, of_trait), running)? {
                method.runs = Runs::Nothing;
                // `eq` of an `Option<Own>` is that of `Own` too, which has the same path.
                let is_other =
                    |own: &Method| (&own.declared, &own.runs) != (&method.declared, &method.runs);
                let others: Vec<_> = ran.into_iter().filter(is_other).collect();
                running.add([method]);
                running.add(others);
                return Ok(());
            }
        }
        let further = match by {
            By::Bound => {
                method.runs = Runs::Open(of_trait.key.clone());
                // Where one of our impls does not have it, the default runs, as below.
                let is_left_out = self.own_of_trait(&of_trait.key).any(|def| match def.key {
                    ImplKey::Own(id) => {
                        let own = &self.links.impl_nodes[&id].methods;
                        !own.iter().any(|own| own.name == name)
                    }
                    ImplKey::Std(_) => false,
                });
                let asked = || of.clone().has(of_trait.clone());
                is_left_out.then(asked).into_iter().collect()
            }
            By::Impl(ImplKey::Std(_)) | By::Language => more,
            By::Impl(ImplKey::Own(id)) => {
                let mut own = self.links.impl_nodes[id].methods.iter();
                match own.find(|own| own.name == name) {
                    Some(own) => {
                        method.runs = Runs::One(AssocId::Method(own.id));
                        Vec::new()
                    }
                    // The default in the trait, such as that of `ne`, can run all else that the impl has.
                    None => vec![of.clone().has(of_trait.clone())],
                }
            }
        };
        running.add([method]);
        let further = match self.lists_runs() {
            true => {
                let at = known.method(id, name).expect("the language knows it");
                self.steps_of_method(solver, (of, of_trait), (id, at), running)?
            }
            false => further,
        };
        self.through(solver, further, running)
    }

    /// What a method of a trait of `std` runs, with itself. `None` if that is not all known, or if nobody takes what it drops.
    fn read(
        &self,
        solver: &mut Solver<'_, 'a>,
        item: StdItem,
        (of, of_trait): (&Ty, &TraitRef),
        running: &mut Running,
    ) -> Found<Option<Vec<Method>>> {
        let args = std::iter::once(Arg::Type(of.clone())).chain(of_trait.args.clone());
        let args = args.map(|arg| Some(StepArg::Is(solver.resolve_arg(&arg))));
        let Some(ran) = self.ran_by_steps(solver.goals(), item, args.collect())? else {
            return Ok(None);
        };
        match &mut running.dropped {
            Some(dropped) => dropped.extend(ran.dropped),
            None if ran.dropped.is_empty() => {}
            None => return Ok(None),
        }
        Ok(Some(ran.methods))
    }

    // ---- `*` ----

    fn step(&self, solver: &mut Solver<'_, 'a>, of: &Ty, is_written: bool) -> Found<Outcome> {
        // These are part of the language.
        let inner = match of {
            Ty::Reference(_, inner) | Ty::Pointer(_, inner) => Some(&**inner),
            of => match self.of_std(of) {
                // The second one is the allocator.
                Some(("boxed::Box", [Arg::Type(inner), ..])) => Some(inner),
                _ => None,
            },
        };
        if let Some(inner) = inner {
            return Ok(Outcome::plain(given_as(solver, inner)?));
        }
        let mut running = Running::default();
        let written = self.trait_for("ops::DerefMut", None, of);
        let is_written = is_written && self.is_taken(solver, of, &written)?;
        let named = match is_written {
            true => ("ops::DerefMut", "deref_mut"),
            false => ("ops::Deref", "deref"),
        };
        let _ = self.asked(solver, of, named, None, &mut running)?;
        borrow_first(&mut running, is_written);
        let of_trait = self.trait_for("ops::Deref", None, of);
        let given = self.given(solver, of, &of_trait, "Target")?;
        Ok(Outcome::new(running, given))
    }

    /// The next one of the types in which rustc looks for something: `*x`, or the slice that an array is. `None` if there
    /// is no such step.
    pub(super) fn step_down(
        &self,
        solver: &mut Solver<'_, 'a>,
        of: &Ty,
        is_written: bool,
    ) -> Found<Option<Outcome>> {
        match of {
            Ty::Array(inner, _) => {
                return Ok(Some(Outcome::plain((Ty::Slice(inner.clone()), Vec::new()))));
            }
            Ty::Pointer(..) => return Ok(None),
            _ => {}
        }
        let deref = self.trait_for("ops::Deref", None, of);
        let mark = solver.mark();
        let choice = solver.choose(of, &deref)?;
        solver.undo(mark);
        Ok(match choice {
            Choice::No => None,
            Choice::Found { .. } | Choice::Maybe(_) => Some(self.step(solver, of, is_written)?),
        })
    }

    /// `x[i]`
    fn indexed(
        &self,
        solver: &mut Solver<'_, 'a>,
        of: &Ty,
        at: &Ty,
        is_written: bool,
    ) -> Found<Outcome> {
        let (running, end) = self.index_end(solver, of, at, is_written)?;
        let of = match end {
            // `running` has its doubts.
            Ok(end) => end.of,
            Err(doubts) => return Ok(Outcome::new(running, (Ty::Open(None), doubts))),
        };
        if let (Ty::Array(inner, _) | Ty::Slice(inner), Ty::Builtin("usize")) = (&of, at) {
            return Ok(Outcome::new(running, given_as(solver, inner)?));
        }
        self.index_of(solver, &of, at, is_written, running)
    }

    /// Of which type `x[i]` takes the `Index`: the first of `x`, `*x`, .. that may have one, whatever it wants for `i`
    /// (`try_index_step` in `rustc_hir_typeck/src/place_op.rs`). For the types of a body, where parts of `at` can be open.
    /// The doubts are about the step: with an impl for `&Lamp` that nobody has read, `x` is not taken apart.
    pub fn index_step(
        &self,
        site: &CodeSite<'a>,
        of: &Ty,
        (at, vars): (&Ty, &[VarKind]),
    ) -> Found<Result<Ty, Vec<Doubt>>> {
        let mut solver = Solver::new(self, site.known());
        solver.is_in_code = true;
        solver.add_vars(vars);
        let of = solver.normal(of)?;
        let (_, end) = self.index_end(&mut solver, &of, at, false)?;
        Ok(end.and_then(|end| match end.doubts.is_empty() {
            true => Ok(end.of),
            false => Err(end.doubts),
        }))
    }

    /// The same, with what runs on the way.
    fn index_end(
        &self,
        solver: &mut Solver<'_, 'a>,
        of: &Ty,
        at: &Ty,
        is_written: bool,
    ) -> Found<(Running, Result<IndexEnd, Vec<Doubt>>)> {
        let mut running = Running::default();
        let is_number = matches!(at, Ty::Var(_)) && solver.is_open_number(at);
        let mut of = of.clone();
        for _ in 0..MAX_STEPS {
            let is_list = matches!(of, Ty::Array(..) | Ty::Slice(_));
            if is_list && (is_number || matches!(at, Ty::Builtin("usize"))) {
                return Ok((running, Ok(IndexEnd::certain(of))));
            }
            match self.has_index(solver, &of)? {
                HasIndex::Yes => return Ok((running, Ok(IndexEnd::certain(of)))),
                HasIndex::No => {}
                // Rule I1 of `design-trait-resolution.md`: as rustc takes the code, an impl that nobody has read and that
                // does not fit is not there.
                HasIndex::Perhaps(doubts) => {
                    let is_fixed = is_number || !self.can_be_converted(at);
                    let exact = self.trait_for("ops::Index", Some(at), &of);
                    let mark = solver.mark();
                    let choice = solver.choose(&of, &exact)?;
                    solver.undo(mark);
                    match choice {
                        Choice::Found { .. } => {
                            return Ok((running, Ok(IndexEnd::certain(of))));
                        }
                        Choice::No if is_fixed => {}
                        Choice::No => {
                            running.doubt(doubts.iter().cloned());
                            return Ok((running, Err(doubts)));
                        }
                        // If it is not this type, there are more `*`.
                        Choice::Maybe(mut doubts) => {
                            running.doubt(doubts.iter().cloned());
                            if self.surely_has_index(solver, &of)? {
                                doubts.clear();
                            }
                            return Ok((running, Ok(IndexEnd { of, doubts })));
                        }
                    }
                }
            }
            let Some(step) = self.step_down(solver, &of, is_written)? else {
                running.doubt([Doubt::NothingFits]);
                return Ok((running, Err(vec![Doubt::NothingFits])));
            };
            let (methods, gaps) = opened(step.runs);
            running.add(methods);
            running.doubt(gaps);
            let (ty, gaps) = opened(step.ty);
            if !gaps.is_empty() {
                running.doubt(gaps.iter().cloned());
                return Ok((running, Err(gaps)));
            }
            of = ty;
        }
        running.doubt([Doubt::TooDeep]);
        Ok((running, Err(vec![Doubt::TooDeep])))
    }

    /// `Index<?>`
    fn any_index(&self, solver: &mut Solver<'_, 'a>) -> TraitRef {
        TraitRef {
            key: TraitKey::Std(self.links.known.trait_named("ops::Index")),
            args: vec![solver.new_var_for(&Arg::Type(Ty::Open(None)))],
            lives: Lives::NONE,
        }
    }

    /// Whether there is an `Index` for `of` whatever else nobody has read, though it can be open which one is taken. rustc asks
    /// no more of this type (`lookup_method_for_operator`, `rustc_hir_typeck/src/method/mod.rs`).
    fn surely_has_index(&self, solver: &mut Solver<'_, 'a>, of: &Ty) -> Found<bool> {
        if matches!(self.of_std(of), Some((path, _)) if INDEXED.contains(&path)) {
            return Ok(true);
        }
        let any = self.any_index(solver);
        let mark = solver.mark();
        let choice = solver.choose(of, &any)?;
        solver.undo(mark);
        match choice {
            Choice::Found { .. } => return Ok(true),
            Choice::No => return Ok(false),
            Choice::Maybe(doubts) if doubts.iter().all(Doubt::is_early) => return Ok(true),
            Choice::Maybe(_) => {}
        }
        for def in self.of_trait(&any.key, of) {
            let mark = solver.mark();
            let fits = solver.fit(def, of, &any)?;
            let has = match fits {
                Some((_, more)) if solver.is_sure_since(mark) => match solver.prove(more)? {
                    Eval::Yes => true,
                    Eval::Maybe(doubts) => doubts.iter().all(Doubt::is_early),
                    Eval::No => false,
                },
                _ => false,
            };
            solver.undo(mark);
            if has && !def.is_negative {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn has_index(&self, solver: &mut Solver<'_, 'a>, of: &Ty) -> Found<HasIndex> {
        let any = self.any_index(solver);
        let mark = solver.mark();
        let choice = solver.choose(of, &any)?;
        solver.undo(mark);
        Ok(match choice {
            Choice::Found { .. } => HasIndex::Yes,
            Choice::No => HasIndex::No,
            Choice::Maybe(doubts) if self.links.known.is_whole() => HasIndex::Perhaps(doubts),
            // The list of `std` says that it does not have all, and `INDEXED` has the rest.
            Choice::Maybe(doubts) => {
                let mut all = doubts.iter();
                let can_have = !all.all(|doubt| matches!(doubt, Doubt::Partial(_)))
                    || !self.own_fitting(solver, of, &any)?.is_empty()
                    || matches!(self.of_std(of), Some((path, _)) if INDEXED.contains(&path));
                match can_have {
                    true => HasIndex::Perhaps(doubts),
                    false => HasIndex::No,
                }
            }
        })
    }

    fn index_of(
        &self,
        solver: &mut Solver<'_, 'a>,
        of: &Ty,
        at: &Ty,
        is_written: bool,
        mut running: Running,
    ) -> Found<Outcome> {
        let read = ("ops::Index", "index");
        let written = self.trait_for("ops::IndexMut", Some(at), of);
        let is_written = is_written && self.is_taken(solver, of, &written)?;
        let taken = match is_written {
            false => self.asked(solver, of, read, Some(at), &mut running)?,
            true => {
                let written = ("ops::IndexMut", "index_mut");
                let _ = self.asked(solver, of, written, Some(at), &mut running)?;
                // `IndexMut` does not say the type, and `index` does not run.
                self.asked(solver, of, read, Some(at), &mut Running::default())?
            }
        };
        let given = match taken {
            Ok(of_trait) => self.given(solver, of, &of_trait, "Output")?,
            Err(doubts) => (Ty::Open(None), doubts),
        };
        Ok(Outcome::new(running, given))
    }

    // ---- `?`, `.await` and `for` ----

    /// Why it is not known what `?` does with this type.
    fn no_try(&self, ty: &Ty) -> Doubt {
        let known = self.links.known;
        match ty {
            Ty::Open(id) => Doubt::Type(*id),
            Ty::Outside { path, .. } => Doubt::ForeignType(path.clone()),
            // The list does not say of each type what it can do
            Ty::Item(TypeKey::Std(id), _) if !known.is_whole() => {
                Doubt::Partial(known.type_of(*id).shown())
            }
            _ => Doubt::NothingFits,
        }
    }

    /// `x?` in the code of `std`, which can say `R: Try`.
    fn tried_by_trait(&self, solver: &mut Solver<'_, 'a>, of: &Ty, given: &Ty) -> Found<Outcome> {
        let mut running = Running::default();
        let _ = self.asked(solver, of, ("ops::Try", "branch"), None, &mut running)?;
        let of_trait = self.trait_for("ops::Try", None, of);
        let (residual, gaps) = self.given(solver, of, &of_trait, "Residual")?;
        match (given, &gaps[..]) {
            (Ty::Open(id), _) => running.doubt([Doubt::Type(*id)]),
            (_, []) => {
                let named = ("ops::FromResidual", "from_residual");
                let _ = self.asked(solver, given, named, Some(&residual), &mut running)?;
            }
            _ => running.doubt(gaps),
        }
        let value = self.given(solver, of, &of_trait, "Output")?;
        Ok(Outcome::new(running, value))
    }

    /// `x?`. `Try` is not stable, so in all packages but `std` these are all types that have it.
    fn tried(&self, solver: &mut Solver<'_, 'a>, of: &Ty, given: &Ty) -> Found<Outcome> {
        let known = self.links.known;
        if known.lists_runs() && !matches!(of, Ty::Open(_)) {
            return self.tried_by_trait(solver, of, given);
        }
        let of_std = |path: &str, inner: &Ty| {
            let args = vec![Arg::Type(inner.clone())];
            Ty::Item(TypeKey::Std(known.type_named(path)), args)
        };
        let (value, error) = match self.of_std(of) {
            Some(("option::Option", [Arg::Type(value)])) => (value.clone(), None),
            Some(("ops::ControlFlow", [_, Arg::Type(value)])) => (value.clone(), None),
            Some(("result::Result", [Arg::Type(value), Arg::Type(error)])) => {
                (value.clone(), Some(error))
            }
            Some(("task::Poll", [Arg::Type(inner)])) => match self.of_std(inner) {
                Some(("result::Result", [Arg::Type(value), Arg::Type(error)])) => {
                    (of_std("task::Poll", value), Some(error))
                }
                Some(("option::Option", [Arg::Type(inner)])) => match self.of_std(inner) {
                    Some(("result::Result", [Arg::Type(value), Arg::Type(error)])) => {
                        let value = of_std("option::Option", value);
                        (of_std("task::Poll", &value), Some(error))
                    }
                    _ => return Ok(Outcome::unknown(self.no_try(inner))),
                },
                _ => return Ok(Outcome::unknown(self.no_try(inner))),
            },
            _ => return Ok(Outcome::unknown(self.no_try(of))),
        };
        let mut running = Running {
            dropped: Some(Vec::new()),
            ..Running::default()
        };
        match (error, error.map(|_| self.error_of(given))) {
            (Some(error), Some(Ok(wanted))) => {
                let (error, wanted) = (solver.normal(error)?, solver.normal(wanted)?);
                match (&error, &wanted) {
                    (Ty::Open(id), _) | (_, Ty::Open(id)) => running.doubt([Doubt::Type(*id)]),
                    _ => {
                        let named = ("convert::From", "from");
                        let _ = self.asked(solver, &wanted, named, Some(&error), &mut running)?;
                    }
                }
            }
            (_, Some(Err(other))) => running.doubt([self.no_try(other)]),
            (_, None) | (None, Some(Ok(_))) => {}
        }
        Ok(Outcome::new(running, given_as(solver, &value)?))
    }

    /// The error in what code with a `?` gives, or the type that does not say it.
    fn error_of<'t>(&self, given: &'t Ty) -> Result<&'t Ty, &'t Ty> {
        match self.of_std(given) {
            Some(("result::Result", [_, Arg::Type(error)])) => Ok(error),
            Some(("task::Poll" | "option::Option", [Arg::Type(inner)])) => self.error_of(inner),
            _ => Err(given),
        }
    }

    fn of_std<'t>(&self, ty: &'t Ty) -> Option<(&'a str, &'t [Arg])> {
        let known = self.links.known;
        match ty {
            Ty::Item(TypeKey::Std(id), args) => Some((known.type_of(*id).std_path(), args)),
            _ => None,
        }
    }

    fn awaited(&self, solver: &mut Solver<'_, 'a>, of: &Ty) -> Found<Outcome> {
        let (mut running, future, given) = self.turned(solver, of, INTO_FUTURE)?;
        match &future {
            // Whoever calls an `async fn` counts as running its code, and only who calls it has this type. The code of an
            // `async` block counts as run where it stands.
            Ty::Opaque(OpaqueId::Async(_), _) | Ty::Open(_) => {}
            Ty::Code(own) if own.id.is_async() => {}
            future => {
                let poll = ("future::Future", "poll");
                let _ = self.asked(solver, future, poll, None, &mut running)?;
            }
        }
        Ok(Outcome::new(running, given))
    }

    fn each(&self, solver: &mut Solver<'_, 'a>, of: &Ty) -> Found<Outcome> {
        let (mut running, iter, given) = self.turned(solver, of, INTO_ITER)?;
        if !matches!(iter, Ty::Open(_)) {
            let next = ("iter::Iterator", "next");
            let _ = self.asked(solver, &iter, next, None, &mut running)?;
        }
        Ok(Outcome::new(running, given))
    }

    /// The first step of `for` and `.await`: what it runs, the iterator or future that it makes, and the type of what that
    /// gives in the end.
    fn turned(
        &self,
        solver: &mut Solver<'_, 'a>,
        of: &Ty,
        (named, made, item): Turning,
    ) -> Found<(Running, Ty, Given)> {
        let mut running = Running {
            dropped: Some(Vec::new()),
            ..Running::default()
        };
        let of_trait = self.trait_for(named.0, None, of);
        let (made, gaps) = self.given(solver, of, &of_trait, made)?;
        if made == *of && !self.reads_source() {
            // `impl<I: Iterator> IntoIterator for I` gives the value as it is.
            let mut method = method_of_std(named.0, named.1, Runs::Outside);
            method.output = made.clone();
            let id = self.links.known.trait_named(named.0);
            if let Some(at) = self.links.known.method(id, named.1)
                && let item = StdItem::OfTrait(id, at as u32)
                && self
                    .read(solver, item, (of, &of_trait), &mut running)?
                    .is_some()
            {
                method.runs = Runs::Nothing;
            }
            running.add([method]);
            if self.lists_runs() {
                let known = self.links.known;
                let id = known.trait_named(named.0);
                let at = known.method(id, named.1).expect("the language knows it");
                // It runs nothing of `I`.
                let _ = self.steps_of_method(solver, (of, &of_trait), (id, at), &mut running)?;
            }
        } else {
            let _ = self.asked(solver, of, named, None, &mut running)?;
        }
        running.doubt(gaps);
        let given = self.given(solver, of, &of_trait, item)?;
        Ok((running, made, given))
    }

    // ---- Conversions ----

    /// Adds what makes a `to` of a `from` (`rustc_hir_typeck::coercion`): only `&` runs code, by its `Deref` steps.
    fn convert(
        &self,
        solver: &mut Solver<'_, 'a>,
        from: &Ty,
        to: &Ty,
        running: &mut Running,
    ) -> Found<()> {
        for ty in [from, to] {
            if let Ty::Open(id) = ty {
                running.doubt([Doubt::Type(*id)]);
                return Ok(());
            }
        }
        let (Ty::Reference(_, own), Ty::Reference(is_written, wanted)) = (from, to) else {
            return Ok(());
        };
        let (mut own, wanted) = (solver.normal(own)?, solver.normal(wanted)?);
        for _ in 0..MAX_STEPS {
            let mark = solver.mark();
            let is_same = solver.equate(&own, &wanted)?;
            if let Some(doubts) = is_same {
                running.doubt(doubts);
                return Ok(());
            }
            solver.undo(mark);
            if self.is_unsized(solver, &own, &wanted)? {
                return Ok(());
            }
            let Some(step) = self.step_down(solver, &own, *is_written)? else {
                running.doubt([Doubt::NothingFits]);
                return Ok(());
            };
            let (methods, gaps) = opened(step.runs);
            running.add(methods);
            running.doubt(gaps);
            let (ty, gaps) = opened(step.ty);
            if !gaps.is_empty() {
                running.doubt(gaps);
                return Ok(());
            }
            own = ty;
        }
        running.doubt([Doubt::TooDeep]);
        Ok(())
    }

    /// Whether `&own` can be a `&wanted` as `&Lamp` is a `&dyn Shape`, which runs nothing.
    fn is_unsized(&self, solver: &mut Solver<'_, 'a>, own: &Ty, wanted: &Ty) -> Found<bool> {
        let Ty::Object(bounds) = wanted else {
            return Ok(false);
        };
        let put = |leaf: Leaf<'_>| match leaf {
            Leaf::Param(ParamKey::Object) => Some(Arg::Type(own.clone())),
            _ => None,
        };
        let goals = bounds.iter().map(|goal| goal.replace(&put)).collect();
        // Without knowing, the next steps are looked at too, and what they run counts.
        Ok(solver.prove(goals)? == Eval::Yes)
    }
}
