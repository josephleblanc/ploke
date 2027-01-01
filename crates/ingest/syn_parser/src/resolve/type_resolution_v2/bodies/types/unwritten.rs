//! What code runs although nobody wrote a call: operators, `for`, `?`, `.await`, and each `*` that the compiler adds.
//!
//! What is converted to what, and how often `x` is taken apart in `x.f`, is decided while the types are found, and noted in
//! [`Typing::turned`]. Which function runs depends on the types in the end, so that is asked here, in one walk over the code
//! (`writeback.rs` in `rustc_hir_typeck/src`). On the way down the walk knows whether a place is changed: then each `*` and
//! `x[i]` in it runs `deref_mut` and `index_mut` (`convert_place_derefs_to_mutable`, `place_op.rs`).

use super::*;
use crate::resolve::impls::{Adjust, Erased, Method, Outcome};

/// A call whose code a value holds.
#[derive(Debug, Clone)]
pub(super) struct ValueCallAt {
    pub(super) place: BodyPlace,
    /// Or why it is not known what the value is.
    pub(super) call: Result<ValueCall<TyAt>, TypeGap>,
}

/// Something that runs at an expression.
pub(in super::super) struct Unwritten {
    pub(in super::super) place: BodyPlace,
    pub(in super::super) what: What,
    pub(in super::super) runs: Runs,
    /// Whether only some of these run, and it is not known which. Else all of them can.
    pub(in super::super) is_choice: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum What {
    /// What the expression itself does. There is one of these for each operator and `for`.
    Operator(ExprId),
    /// Each `*` that is added to its value. Only if one of them is a call, or can be.
    Deref,
    /// The value is dropped, perhaps. Only if that can run something.
    Drop,
}

/// A place where a type is forgotten, with what was known before and what is left.
#[derive(Debug, Clone)]
pub(super) struct ErasedAt {
    pub(super) place: BodyPlace,
    /// Or why it is not known whether and what.
    pub(super) types: Result<Erased<TyAt>, TypeGap>,
}

/// Whether code behind this type can be that of any value, or if nobody knows.
fn can_be_erased(ty: &Ty) -> bool {
    match ty {
        Ty::Object(_) | Ty::Function { .. } => true,
        Ty::Open(_) | Ty::Outside { .. } | Ty::Assoc(_) => true,
        _ => false,
    }
}

type Runs = Answer<Vec<Method>, Doubt>;

/// Whether the place that an expression is gets changed, or borrowed with `&mut`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Changed {
    No,
    Yes,
    /// The method that is called on it is not known, for example.
    Maybe,
}

impl Changed {
    fn by(is_changed: bool) -> Self {
        match is_changed {
            true => Self::Yes,
            false => Self::No,
        }
    }

    fn or(self, is_changed: bool) -> Self {
        match is_changed {
            true => Self::Yes,
            false => self,
        }
    }
}

impl<'a> Typing<'_, 'a, '_> {
    /// Notes what runs in `body`, whose types are all found. Its method calls are those from number `first_call` on.
    pub(super) fn note_runs(
        &mut self,
        params: &[(PatId, TyAt)],
        body: ExprId,
        first_call: usize,
    ) -> Found<()> {
        let _runs = tracing::trace_span!("index/read code/bodies/types in bodies/unwritten calls")
            .entered();
        let calls = self.calls.iter().enumerate().skip(first_call);
        let calls = calls.map(|(at, call)| (call.id, at)).collect();
        let held = &self.meant.held;
        let kept = held.kept.iter().filter_map(|value| match value {
            CodeValue::Expr(id) => Some(*id),
            // These are asked where the loop, operator or function is.
            CodeValue::Param(_)
            | CodeValue::Iterator(_)
            | CodeValue::Element(_)
            | CodeValue::Future(_) => None,
        });
        let mut walk = Walk {
            kept: kept.collect(),
            given: held.given.iter().copied().collect(),
            drops: FxHashMap::default(),
            typing: self,
            calls,
        };
        for (pat, ty) in params {
            walk.dropped_param(*pat, *ty)?;
        }
        walk.expr(body, Changed::No)?;
        self.turned.clear();
        Ok(())
    }

    /// An expression that the walk did not reach is a gap, and not one where nothing runs.
    pub(super) fn note_missed(&mut self) {
        let code = self.code;
        // Constants, for which nothing is added.
        let mut in_patterns = Vec::new();
        for (_, pat) in code.pats.iter() {
            match pat {
                Pat::Value(value) => in_patterns.push(*value),
                Pat::Range { start, end, .. } => {
                    in_patterns.extend([*start, *end].iter().flatten())
                }
                _ => {}
            }
        }
        while let Some(id) = in_patterns.pop() {
            self.walked[code.number_of(id)] = true;
            match &code[id] {
                // `-1`
                Expr::Operator(own) => in_patterns.push(code[*own].of),
                Expr::Macro(call) => {
                    if let Expanded::Expr(made) = code[*call].made {
                        in_patterns.push(made);
                    }
                }
                _ => {}
            }
        }
        let missed = code.exprs.iter().map(|(id, _)| id);
        let missed: Vec<_> = missed
            .filter(|id| !self.walked[code.number_of(*id)])
            .collect();
        for at in missed {
            let runs = self.unknown(TypeGap::Missed);
            self.unwritten.push(Unwritten {
                place: code.sign(at),
                what: What::Deref,
                runs,
                is_choice: false,
            });
        }
    }

    /// Whether any `*` on a value of this type can be a call.
    pub(super) fn has_deref(&mut self, ty: TyAt) -> Found<bool> {
        if let Kind::Unknown(_) = self.kind(ty) {
            return Ok(true);
        }
        let ty = self.tree(ty);
        // As many as there can be: nothing is found beyond the last one.
        let runs = self.impls.derefs(&self.site, &ty, (usize::MAX, false))?;
        Ok(!matches!(runs, Answer::All(all) if all.is_empty()))
    }

    pub(super) fn unknown(&mut self, gap: TypeGap) -> Runs {
        let hole = self.hole(gap);
        self.unknown_as(hole)
    }

    /// The gaps of `hole`.
    fn unknown_as(&mut self, hole: TyAt) -> Runs {
        let Ty::Open(id) = self.tree(hole) else {
            unreachable!("nobody knows it");
        };
        Answer::new(Vec::new(), vec![Doubt::Type(id)])
    }
}

struct Walk<'t, 'w, 'a, 'g> {
    typing: &'t mut Typing<'w, 'a, 'g>,
    /// The number of each call in `Typing::calls`.
    calls: HashMap<MethodCallId, usize>,
    /// The values that can be dropped here, and those that the caller gets.
    kept: HashSet<ExprId>,
    given: HashSet<ExprId>,
    /// What was asked at this site.
    drops: FxHashMap<TyAt, Runs>,
}

impl<'a> Walk<'_, '_, 'a, '_> {
    fn add(&mut self, at: ExprId, what: What, runs: Runs) {
        self.add_one_of(at, what, [runs, Answer::All(Vec::new())]);
    }

    /// What runs is the first one, or the second one if that is not empty.
    fn add_one_of(&mut self, at: ExprId, what: What, [runs, other]: [Runs; 2]) {
        let parts = |runs: Runs| match runs {
            Answer::All(all) => (all, Vec::new()),
            Answer::AtLeast(some) => (some.found.clone(), some.gaps().to_vec()),
        };
        let ((mut methods, mut gaps), (more, doubts)) = (parts(runs), parts(other));
        let is_choice = what == What::Drop || !more.is_empty() && more != methods;
        for own in more {
            if !methods.contains(&own) {
                methods.push(own);
            }
        }
        for own in doubts {
            if !gaps.contains(&own) {
                gaps.push(own);
            }
        }
        let is_asked = matches!(what, What::Operator(_));
        if is_asked || !methods.is_empty() || !gaps.is_empty() {
            self.typing.unwritten.push(Unwritten {
                place: self.typing.code.sign(at),
                what,
                runs: Answer::new(methods, gaps),
                is_choice,
            });
        }
    }

    /// What `ask` says for a place that is changed as `changed` says.
    fn add_by(
        &mut self,
        (at, what): (ExprId, What),
        changed: Changed,
        ask: impl Fn(&Impls<'a>, &CodeSite<'a>, bool) -> Found<Runs>,
    ) -> Found<()> {
        let (impls, site) = (self.typing.impls, self.typing.site.clone());
        let runs = ask(impls, &site, changed == Changed::Yes)?;
        let other = match changed {
            Changed::Maybe => ask(impls, &site, true)?,
            Changed::No | Changed::Yes => Answer::All(Vec::new()),
        };
        self.add_one_of(at, what, [runs, other]);
        Ok(())
    }

    fn type_of(&mut self, id: ExprId) -> TyAt {
        match self.typing.exprs[self.typing.code.number_of(id)] {
            Some(ty) => ty,
            None => self.typing.hole(TypeGap::Missed),
        }
    }

    /// The type of the value of `id` where it is used.
    fn type_after(&mut self, id: ExprId) -> Ty {
        let ty = match self.typing.turned.get(&id) {
            Some(Turned::To(to)) => *to,
            _ => self.type_of(id),
        };
        self.typing.tree(ty)
    }

    // ---- What is dropped ----

    /// Most values are of types that the language itself has, and these need no question.
    fn has_no_drop(&self, ty: TyAt) -> bool {
        let table = &self.typing.table;
        match self.typing.kind(ty) {
            Kind::Builtin(_) | Kind::Never | Kind::Reference(_) | Kind::Pointer(_) => true,
            Kind::Tuple | Kind::Array | Kind::Slice => {
                table.types(ty).all(|part| self.has_no_drop(part))
            }
            Kind::Other(rest) => matches!(table.rest(rest), Ty::Function { .. }),
            Kind::Item(_) | Kind::Code(_) | Kind::Unknown(_) => false,
        }
    }

    /// What runs if a value of this type is dropped, perhaps by the caller that gets it.
    fn drops_of(&mut self, ty: TyAt, is_given: bool) -> Found<Runs> {
        if self.has_no_drop(ty) {
            return Ok(Answer::All(Vec::new()));
        }
        let runs = match self.drops.get(&ty) {
            Some(known) => known.clone(),
            None => {
                let tree = self.typing.tree(ty);
                let runs = self.typing.impls.drops(&self.typing.site, &tree)?;
                self.drops.insert(ty, runs.clone());
                runs
            }
        };
        let is_nothing = matches!(&runs, Answer::All(all) if all.is_empty());
        if !is_nothing && self.typing.impls.reads_source() {
            self.typing.dropped.push((ty, is_given));
        }
        Ok(runs)
    }

    fn dropped_param(&mut self, pat: PatId, ty: TyAt) -> Found<()> {
        let runs = self.drops_of(ty, false)?;
        if !matches!(&runs, Answer::All(all) if all.is_empty()) {
            self.typing.unwritten.push(Unwritten {
                place: self.typing.code.place_of(pat),
                what: What::Drop,
                runs,
                is_choice: true,
            });
        }
        Ok(())
    }

    /// The value of `id` itself, before something is added to it: what that makes has the same things in it.
    fn dropped(&mut self, id: ExprId) -> Found<()> {
        let is_given = self.given.contains(&id);
        if !is_given && !self.kept.contains(&id) {
            return Ok(());
        }
        // Whatever the type of a `1` is, it has nothing to drop.
        if let Expr::Literal(_) = self.typing.code[id] {
            return Ok(());
        }
        let ty = self.type_of(id);
        let runs = self.drops_of(ty, is_given)?;
        let before = self.typing.unwritten.len();
        self.add(id, What::Drop, runs);
        if is_given {
            let mut given = self.typing.unwritten.split_off(before);
            self.typing.given_away.append(&mut given);
        }
        Ok(())
    }

    /// What `into_iter` and `into_future` make.
    fn dropped_turned(&mut self, at: ExprId, of: ExprId, is_loop: bool) -> Found<()> {
        let ty = self.type_after(of);
        let site = &self.typing.site;
        let runs = self.typing.impls.drops_of_turned(site, &ty, is_loop)?;
        if self.typing.impls.reads_source() {
            let site = self.typing.site.clone();
            for ty in self.typing.impls.types_of_turned(&site, &ty, is_loop)? {
                let is_open = |ty: &Ty| match ty {
                    Ty::Open(id) => !matches!(id, Some(OpenId::Code(_))),
                    Ty::Var(_) => true,
                    _ => false,
                };
                let ty = match ty.any(&mut |ty| is_open(ty)) {
                    true => self.typing.hole(TypeGap::Package),
                    false => self.typing.keyed(&ty),
                };
                self.typing.dropped.push((ty, false));
            }
        }
        self.add(at, What::Drop, runs);
        Ok(())
    }

    // ---- What is added to a value ----

    /// Notes each `*` that is added to the value of `id`, and returns whether the place that it is gets changed.
    fn turned(&mut self, id: ExprId, changed: Changed) -> Found<Changed> {
        match self.typing.turned.get(&id) {
            Some(Turned::To(to) | Turned::Whole(to)) => {
                let to = *to;
                let from = self.type_of(id);
                self.erased(id, from, to)?;
            }
            Some(Turned::Unclear(gap)) => {
                let gap = gap.clone();
                let from = self.type_of(id);
                if self.typing.is_convertible(from) {
                    let hole = self.typing.hole(gap);
                    self.erased(id, from, hole)?;
                }
            }
            None | Some(Turned::By(_) | Turned::Steps(_)) => {}
            // Nothing is forgotten between two of the same type.
            Some(Turned::Again(_)) => {}
        }
        // Whatever the type of a `1` or `"a"` is, it has no `Deref`.
        if let Expr::Literal(_) = self.typing.code[id] {
            return Ok(changed);
        }
        match self.typing.turned.get(&id).cloned() {
            None | Some(Turned::Whole(_)) => Ok(changed),
            Some(Turned::By(by)) => self.turned_by(id, &by, changed),
            Some(Turned::To(to)) => {
                let from = self.type_of(id);
                self.turned_to(id, (from, to), changed)
            }
            Some(Turned::Steps(gap)) => {
                let ty = self.type_of(id);
                if self.typing.has_deref(ty)? {
                    let runs = self.typing.unknown(gap);
                    self.add(id, What::Deref, runs);
                }
                Ok(changed)
            }
            // `&mut *x` changes the place, and no `*` in it is a call.
            Some(Turned::Again(_)) => {
                let ty = self.type_of(id);
                Ok(match (self.typing.kind(ty), changed) {
                    (Kind::Reference(true) | Kind::Unknown(_), Changed::No) => Changed::Maybe,
                    _ => changed,
                })
            }
            Some(Turned::Unclear(gap)) => {
                let ty = self.type_of(id);
                if self.can_deref(ty)? {
                    let runs = self.typing.unknown(gap);
                    self.add(id, What::Deref, runs);
                }
                // A `&mut` can become another one, for which the place has to be changed.
                Ok(match (self.typing.kind(ty), changed) {
                    (Kind::Reference(true) | Kind::Unknown(_), Changed::No) => Changed::Maybe,
                    _ => changed,
                })
            }
        }
    }

    /// Notes the type that is forgotten where a `from` becomes a `to`.
    fn erased(&mut self, at: ExprId, from: TyAt, to: TyAt) -> Found<()> {
        let (from, to) = (self.typing.deep(from), self.typing.deep(to));
        if from == to {
            return Ok(());
        }
        let (from, to) = (self.typing.tree(from), self.typing.tree(to));
        // Nearly all types have no such part.
        if !to.any(&mut can_be_erased) {
            return Ok(());
        }
        let site = &self.typing.site;
        let found = self.typing.impls.erased(site, &from, &to)?;
        let types = match found {
            Answer::All(None) => return Ok(()),
            Answer::All(Some(own)) => {
                let from = self.typing.keyed(&own.from);
                let to = self.typing.keyed(&own.to);
                let is_borrowed = own.is_borrowed;
                Ok(Erased {
                    from,
                    to,
                    is_borrowed,
                })
            }
            Answer::AtLeast(some) => Err(self.typing.gap_from(some.gaps())),
        };
        let place = self.typing.code.sign(at);
        self.typing.erased.push(ErasedAt { place, types });
        Ok(())
    }

    fn turned_by(&mut self, id: ExprId, by: &[Adjust], changed: Changed) -> Found<Changed> {
        let changed = changed.or(by.contains(&Adjust::Reference { is_mutable: true }));
        let count = by.iter().take_while(|by| **by == Adjust::Deref).count();
        if count > 0 {
            let of = self.type_of(id);
            let of = self.typing.tree(of);
            self.add_by((id, What::Deref), changed, |impls, site, is_written| {
                impls.derefs(site, &of, (count, is_written))
            })?;
        }
        Ok(changed)
    }

    /// A value of the type `from` that is at `id` is converted to `to`.
    fn turned_to(
        &mut self,
        id: ExprId,
        (from, to): (TyAt, TyAt),
        changed: Changed,
    ) -> Found<Changed> {
        if self.typing.can_be_alias(from, to) {
            if self.can_deref(from)? {
                let runs = self.typing.unknown(TypeGap::Package);
                self.add(id, What::Deref, runs);
            }
            return Ok(match changed {
                Changed::No => Changed::Maybe,
                _ => changed,
            });
        }
        let is_mutable = match (self.typing.kind(from), self.typing.kind(to)) {
            (Kind::Reference(_), Kind::Reference(is_mutable)) => is_mutable,
            // To a pointer there are no steps.
            (Kind::Reference(_) | Kind::Unknown(_), Kind::Pointer(is_mutable)) => {
                return Ok(changed.or(is_mutable));
            }
            (Kind::Unknown(_), _) => {
                let hole = self.typing.hole_like(from);
                let runs = self.typing.unknown_as(hole);
                self.add(id, What::Deref, runs);
                return Ok(match self.typing.kind(to) {
                    Kind::Reference(is_mutable) => changed.or(is_mutable),
                    _ if changed == Changed::No => Changed::Maybe,
                    _ => changed,
                });
            }
            (Kind::Reference(_), Kind::Unknown(_)) => {
                if self.can_deref(from)? {
                    let hole = self.typing.hole_like(to);
                    let runs = self.typing.unknown_as(hole);
                    self.add(id, What::Deref, runs);
                }
                return Ok(match changed {
                    Changed::No => Changed::Maybe,
                    _ => changed,
                });
            }
            _ => return Ok(changed),
        };
        let (from, to) = (self.typing.tree(from), self.typing.tree(to));
        if from != to {
            let site = &self.typing.site;
            let runs = self.typing.impls.converted(site, &from, &to)?;
            self.add(id, What::Deref, runs);
        }
        Ok(changed.or(is_mutable))
    }

    /// Whether the compiler can add a `*` that is a call where the value is converted. That it does only with references.
    fn can_deref(&mut self, ty: TyAt) -> Found<bool> {
        match self.typing.kind(ty) {
            Kind::Reference(_) | Kind::Unknown(_) => self.typing.has_deref(ty),
            _ if self.typing.is_outside(ty) => self.typing.has_deref(ty),
            _ => Ok(false),
        }
    }

    // ---- The code ----

    fn exprs(&mut self, ids: &[ExprId]) -> Found<()> {
        ids.iter().try_for_each(|id| self.expr(*id, Changed::No))
    }

    fn expr(&mut self, id: ExprId, changed: Changed) -> Found<()> {
        let changed = self.turned(id, changed)?;
        self.inside(id, changed)
    }

    /// Without what is added to the value of `id`.
    fn inside(&mut self, id: ExprId, changed: Changed) -> Found<()> {
        let code = self.typing.code;
        self.typing.walked[code.number_of(id)] = true;
        self.dropped(id)?;
        match &code[id] {
            Expr::Path(_)
            | Expr::Literal(_)
            | Expr::Continue { .. }
            | Expr::Underscore
            | Expr::Unread => Ok(()),
            Expr::Block(kind, block) => match kind {
                BlockKind::Plain | BlockKind::Unsafe | BlockKind::Const | BlockKind::Labeled(_) => {
                    self.block(*block)
                }
                BlockKind::Async { .. } => self.apart(id, |walk| walk.block(*block)),
                BlockKind::Try => {
                    let given = self.typing.hole(TypeGap::Async);
                    self.with_given(given, |walk| walk.block(*block))
                }
            },
            Expr::Closure(own) => {
                let ty = self.type_of(id);
                let params = match self.typing.kind(ty) {
                    Kind::Code(_) => self.typing.signature(ty).0,
                    _ => vec![self.typing.hole_like(ty); own.params.len()],
                };
                for (param, ty) in own.params.iter().zip(params) {
                    self.dropped_param(param.pat, ty)?;
                }
                self.apart(id, |walk| walk.expr(own.body, Changed::No))
            }
            Expr::If {
                condition,
                then,
                other,
            } => {
                self.exprs(&[*condition, *then])?;
                self.exprs(other.as_slice())
            }
            Expr::Let { pat, value } => {
                let is_changed = self.typing.has_ref_mut(*pat);
                self.expr(*value, Changed::by(is_changed))
            }
            Expr::Loop { body, .. } => self.expr(*body, Changed::No),
            Expr::While {
                condition, body, ..
            } => self.exprs(&[*condition, *body]),
            Expr::For(own) => {
                let own = &code[*own];
                self.expr(own.over, Changed::No)?;
                self.operation(id, own.over, Operation::Each)?;
                self.dropped_turned(id, own.over, true)?;
                self.expr(own.body, Changed::No)
            }
            Expr::Match { of, arms } => {
                let mut pats = arms.iter().map(|arm| arm.pat);
                let is_changed = pats.any(|pat| self.typing.has_ref_mut(pat));
                self.expr(*of, Changed::by(is_changed))?;
                for arm in arms {
                    self.exprs(arm.guard.as_slice())?;
                    self.expr(arm.body, Changed::No)?;
                }
                Ok(())
            }
            Expr::Call(call) => {
                let call = &code[*call];
                self.callee(call.callee, call.args.len())?;
                self.exprs(&call.args)
            }
            Expr::MethodCall(call) => {
                self.receiver(*call)?;
                self.exprs(&code[*call].args)
            }
            Expr::Operator(own) => self.operator(id, *own, changed),
            Expr::Lazy(_, left, right) => self.exprs(&[*left, *right]),
            Expr::Struct { fields, rest, .. } => {
                for (_, value) in fields {
                    self.expr(*value, Changed::No)?;
                }
                self.exprs(rest.as_slice())
            }
            Expr::Field { of, .. } => self.expr(*of, changed),
            Expr::Ref { is_mut, of, .. } => self.expr(*of, Changed::by(*is_mut)),
            Expr::Assign { to, value } => {
                self.target(*to)?;
                self.expr(*value, Changed::No)
            }
            Expr::Cast { of, .. } => self.expr(*of, Changed::No),
            Expr::Tuple(parts) | Expr::Array(parts) => self.exprs(parts),
            Expr::Repeat { value, len } => self.exprs(&[*value, *len]),
            Expr::Range { start, end, .. } => {
                self.exprs(start.as_slice())?;
                self.exprs(end.as_slice())
            }
            Expr::Return(value) | Expr::Break { value, .. } | Expr::Yield(value) => {
                self.exprs(value.as_slice())
            }
            Expr::Macro(call) => match code[*call].made {
                Expanded::Expr(made) => self.expr(made, changed),
                // That it is not read is a gap of its own.
                Expanded::Not(_) | Expanded::Pat(_) | Expanded::Type(_) | Expanded::Statements => {
                    Ok(())
                }
            },
        }
    }

    fn block(&mut self, id: BlockId) -> Found<()> {
        let own_site = self.typing.meant.sites.get(&id);
        if own_site.is_some() {
            self.drops.clear();
        }
        let site = match own_site {
            Some(site) => std::mem::replace(&mut self.typing.site, site.clone()),
            None => self.typing.site.clone(),
        };
        for statement in &self.typing.code[id].statements {
            match statement {
                Statement::Let {
                    pat, value, other, ..
                } => {
                    if let Some(value) = value {
                        let is_changed = self.typing.has_ref_mut(*pat);
                        self.expr(*value, Changed::by(is_changed))?;
                    }
                    self.exprs(other.as_slice())?;
                }
                Statement::Expr { code, .. } => self.expr(*code, Changed::No)?,
                // That it is not read is a gap of its own.
                Statement::Macro(_) => {}
            }
        }
        self.typing.site = site;
        if own_site.is_some() {
            self.drops.clear();
        }
        Ok(())
    }

    /// The code of a closure or `async` block, whose `?` gives what that gives.
    fn apart(&mut self, id: ExprId, read: impl FnOnce(&mut Self) -> Found<()>) -> Found<()> {
        let ty = self.type_of(id);
        let given = match self.typing.kind(ty) {
            Kind::Code(_) => self.typing.signature(ty).1,
            _ => self.typing.hole_like(ty),
        };
        self.with_given(given, read)
    }

    fn with_given(&mut self, given: TyAt, read: impl FnOnce(&mut Self) -> Found<()>) -> Found<()> {
        let given = std::mem::replace(&mut self.typing.given, given);
        read(self)?;
        self.typing.given = given;
        Ok(())
    }

    /// The left side of a `=`.
    fn target(&mut self, to: ExprId) -> Found<()> {
        let code = self.typing.code;
        self.typing.walked[code.number_of(to)] = true;
        if !self.typing.is_taken_apart(to) {
            return match &code[to] {
                // `..`
                Expr::Range { .. } => Ok(()),
                _ => {
                    self.expr(to, Changed::Yes)?;
                    self.part(to)
                }
            };
        }
        match &code[to] {
            Expr::Tuple(parts) | Expr::Array(parts) => {
                parts.iter().try_for_each(|part| self.target(*part))
            }
            Expr::Struct { fields, .. } => {
                let mut fields = fields.iter();
                fields.try_for_each(|(_, part)| self.target(*part))
            }
            Expr::Call(call) => {
                let mut args = code[*call].args.iter();
                args.try_for_each(|part| self.target(*part))
            }
            Expr::Macro(call) => match code[*call].made {
                Expanded::Expr(made) => self.target(made),
                _ => Ok(()),
            },
            _ => Ok(()),
        }
    }

    /// What `(a, b) = value` puts into `a` is converted, as in `a = x`. It has no expression, so this is noted at `a`.
    fn part(&mut self, to: ExprId) -> Found<()> {
        let Some(from) = self.typing.parts.remove(&to) else {
            return Ok(());
        };
        let to_ty = self.type_of(to);
        self.erased(to, from, to_ty)?;
        let is_plain = match self.typing.kind(to_ty) {
            Kind::Reference(_) | Kind::Pointer(_) | Kind::Unknown(_) => false,
            _ => !self.typing.is_outside(to_ty),
        };
        if !is_plain {
            self.turned_to(to, (from, to_ty), Changed::No)?;
        }
        Ok(())
    }

    /// `x` in `x.name()`. If it is not known which method is called, neither is what is done to `x`.
    fn receiver(&mut self, id: MethodCallId) -> Found<()> {
        let of = self.typing.code[id].of;
        let found = &self.typing.calls[self.calls[&id]].found;
        if let Answer::All(found) = found
            && let Some(method) = found.meant()
            && let Some(by) = method.object().cloned()
        {
            let method = Some(method.declared.clone());
            let by = self.typing.keyed(&by);
            self.typing.value_calls.push(ValueCallAt {
                place: self.typing.code.sign(of),
                call: Ok(ValueCall { by, method }),
            });
        }
        let (found, doubts) = match &self.typing.calls[self.calls[&id]].found {
            Answer::All(found) => (found, &found.undecided),
            Answer::AtLeast(more) => (&more.found, &more.gaps().to_vec()),
        };
        // Several methods can still be found after the same steps.
        let outside = found.outside.as_ref().map(|outside| outside.one.as_deref());
        let all = found.methods.iter().map(Some).chain(outside);
        let all = all.map(|method| method.map(|method| &method.by));
        let by = match all.dedup().exactly_one() {
            Ok(Some(by)) if doubts.is_empty() => by.clone(),
            _ => {
                let doubts = match doubts.is_empty() {
                    true => vec![Doubt::NothingFits],
                    false => doubts.clone(),
                };
                let ty = self.type_of(of);
                let is_literal = matches!(self.typing.code[of], Expr::Literal(_));
                if !is_literal && self.typing.has_deref(ty)? {
                    self.add(of, What::Deref, Answer::new(Vec::new(), doubts));
                }
                return self.inside(of, Changed::Maybe);
            }
        };
        let ty = self.type_of(of);
        let site = self.typing.site.clone();
        let taken = self.typing.taken_reference(&site, ty, &by)?;
        let changed = self.turned_by(of, &by, Changed::by(taken == Some(true)))?;
        self.inside(of, changed)
    }

    /// `f` in `f()`, if that is a value and not the name of a function.
    fn value_call(&mut self, id: ExprId, count: usize) -> Found<()> {
        let mut ty = self.type_of(id);
        let mut refs = 0;
        while let Kind::Reference(_) = self.typing.kind(ty) {
            ty = self.typing.inner(ty);
            refs += 1;
        }
        let call = match (self.typing.kind(ty), self.typing.turned.get(&id)) {
            (Kind::Unknown(_), _) => match self.typing.gap_of(ty) {
                TypeGap::Callee => return Ok(()),
                gap => Err(gap),
            },
            (_, Some(Turned::Steps(gap))) => Err(gap.clone()),
            (_, turned) => {
                let at = match turned {
                    Some(Turned::By(by)) => by.len() - refs,
                    _ => 0,
                };
                let of = self.typing.tree(ty);
                let site = &self.typing.site;
                let of = match at {
                    0 => of,
                    at => {
                        let mut steps = match self.typing.impls.steps(site, &of)? {
                            Answer::All(steps) => steps,
                            Answer::AtLeast(some) => some.found,
                        };
                        steps.swap_remove(at)
                    }
                };
                match self.typing.impls.code_called(site, &of, count)? {
                    Ok(by) => Ok(ValueCall {
                        by: self.typing.keyed(&by),
                        method: None,
                    }),
                    Err(doubts) => Err(self.typing.gap_from(&doubts)),
                }
            }
        };
        let place = self.typing.code.sign(id);
        self.typing.value_calls.push(ValueCallAt { place, call });
        Ok(())
    }

    /// `f` in `f()`. If it is called as a `FnMut`, a place such as `self.f` is changed by that.
    fn callee(&mut self, id: ExprId, count: usize) -> Found<()> {
        self.value_call(id, count)?;
        let mut changed = Changed::No;
        if self.typing.is_place(id) && !matches!(self.typing.code[id], Expr::Path(_)) {
            let mut ty = self.type_of(id);
            while let Kind::Reference(_) = self.typing.kind(ty) {
                ty = self.typing.inner(ty);
            }
            let site = self.typing.site.clone();
            changed = match self.typing.called_as(&site, ty, count)? {
                Ok(kind) => Changed::by(kind == Some(CallKind::FnMut)),
                Err(_) => Changed::Maybe,
            };
        }
        self.expr(id, changed)
    }

    fn operation(&mut self, id: ExprId, of: ExprId, operation: Operation<'_>) -> Found<()> {
        let of = self.type_after(of);
        let site = &self.typing.site;
        let Outcome { runs, dropped, .. } = self.typing.impls.operation(site, &of, operation)?;
        self.add(id, What::Operator(id), runs);
        self.add(id, What::Drop, Answer::All(dropped));
        Ok(())
    }

    fn operator(&mut self, id: ExprId, own: OperatorId, changed: Changed) -> Found<()> {
        let own = &self.typing.code[own];
        let (of, other) = (own.of, own.other);
        let at = match other {
            Some(other) => self.type_after(other),
            None => Ty::Open(None),
        };
        let given = self.typing.tree(self.typing.given);
        let operation = match own.kind {
            OperatorKind::Deref | OperatorKind::Index => {
                self.expr(of, changed)?;
                let ty = self.type_after(of);
                if own.kind == OperatorKind::Deref {
                    return self.add_by(
                        (id, What::Operator(id)),
                        changed,
                        |impls, site, is_written| {
                            let operation = Operation::Deref { is_written };
                            Ok(impls.operation(site, &ty, operation)?.runs)
                        },
                    );
                }
                self.add_by((of, What::Deref), changed, |impls, site, is_written| {
                    let [steps, _] = impls.index_runs(site, &ty, (&at, is_written))?;
                    Ok(steps)
                })?;
                self.add_by(
                    (id, What::Operator(id)),
                    changed,
                    |impls, site, is_written| {
                        let [_, own] = impls.index_runs(site, &ty, (&at, is_written))?;
                        Ok(own)
                    },
                )?;
                return self.exprs(other.as_slice());
            }
            OperatorKind::Not => Operation::Not,
            OperatorKind::Neg => Operation::Neg,
            OperatorKind::Math(op) => Operation::Math(op, &at),
            OperatorKind::MathAssign(op) => Operation::MathAssign(op, &at),
            OperatorKind::Equal(is_equal) => Operation::Equal(is_equal, &at),
            OperatorKind::Order(op) => Operation::Order(op, &at),
            OperatorKind::Await => Operation::Await,
            OperatorKind::Try => Operation::Try { given: &given },
        };
        let is_changed = matches!(own.kind, OperatorKind::MathAssign(_));
        self.expr(of, Changed::by(is_changed))?;
        self.operation(id, of, operation)?;
        if own.kind == OperatorKind::Await {
            self.dropped_turned(id, of, false)?;
        }
        self.exprs(other.as_slice())
    }
}
