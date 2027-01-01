//! Places where rustc had to know a type, and ploke did not: M4 in section 8 of `design-inference.md`.
//!
//! What `x.name()`, `x.f`, `x[i]`, `f()`, `*x`, `a + b`, `for`, `?` and a pattern mean depends on a type that is known there
//! (`structurally_resolve_type`, `rustc_hir_typeck/src/fn_ctxt/_impl.rs`). If ploke learns it from code that follows, it looks
//! again. The types in the end are true, so what it finds is what rustc has found, and it is *equal* to what stood for it.

use super::*;

/// What is looked at again. `given` and `inputs` are unknowns that stand for what it gives and takes.
pub(super) enum Look {
    /// By its number in [`Typing::calls`].
    Method(usize, Place),
    /// The value of the expression is called.
    Value {
        of: ExprId,
        ty: TyAt,
        place: Place,
    },
    /// What the code around a call needs says something about its arguments.
    Hint {
        around: TyAt,
        output: TyAt,
        inputs: Vec<TyAt>,
    },
    Field {
        of: ExprId,
        name: Name,
        ty: TyAt,
        given: TyAt,
    },
    Index {
        of: TyAt,
        at: TyAt,
        given: TyAt,
    },
    /// `*x`, `!x`, `-x`, `x.await` or `x?`
    Unary {
        kind: OperatorKind,
        of: TyAt,
        given: TyAt,
    },
    Binary {
        id: OperatorId,
        left: TyAt,
        right: TyAt,
        given: TyAt,
    },
    /// The left side is a number. If the right one is too, both are the same and no trait counts.
    Numbers {
        id: OperatorId,
        left: TyAt,
        right: TyAt,
        given: TyAt,
    },
    Each {
        over: TyAt,
        given: TyAt,
    },
    Pattern {
        id: PatId,
        ty: TyAt,
        taken: Taken,
    },
    /// The left side of `(a, b) = value`, with its places and what each of them gets.
    Apart {
        to: ExprId,
        ty: TyAt,
        places: Vec<(ExprId, TyAt)>,
    },
    /// A number in a pattern.
    Constant {
        own: TyAt,
        ty: TyAt,
    },
    Closure {
        place: TyAt,
        kind: TyAt,
        params: Vec<TyAt>,
        given: TyAt,
    },
    /// What the code around `&x` needs says something about `x`, the value of `of`.
    Behind {
        of: ExprId,
        around: TyAt,
        inner: TyAt,
    },
    /// The same for the parts of `(x, y)`.
    Tuple {
        around: TyAt,
        parts: Vec<TyAt>,
    },
    /// The same for those of `[x, y]` and `[x; 2]`.
    List {
        around: TyAt,
        part: TyAt,
    },
    /// The same for a struct literal.
    Shaped {
        ty: TyAt,
        around: TyAt,
    },
}

/// Where a call stands whose function is not known.
#[derive(Clone)]
pub(super) struct Place {
    pub(super) args: Vec<ExprId>,
    pub(super) inputs: Vec<TyAt>,
    pub(super) given: TyAt,
    /// What the code around it needs.
    pub(super) around: Option<TyAt>,
}

impl Look {
    /// The types that decide it.
    pub(super) fn about(&self, calls: &[Asked<'_>]) -> Vec<TyAt> {
        match self {
            Self::Method(at, _) => vec![calls[*at].of],
            Self::Value { ty, .. }
            | Self::Field { ty, .. }
            | Self::Pattern { ty, .. }
            | Self::Apart { ty, .. }
            | Self::Constant { ty, .. } => vec![*ty],
            Self::Hint { around, .. }
            | Self::Behind { around, .. }
            | Self::Tuple { around, .. }
            | Self::List { around, .. }
            | Self::Shaped { around, .. } => vec![*around],
            Self::Index { of, at, .. } => vec![*of, *at],
            Self::Unary { of, .. } => vec![*of],
            Self::Binary { left, .. } => vec![*left],
            Self::Numbers { right, .. } => vec![*right],
            Self::Each { over, .. } => vec![*over],
            Self::Closure { place, .. } => vec![*place],
        }
    }
}

impl<'a> Typing<'_, 'a, '_> {
    /// Something that the code around an expression says as soon as it is known what that needs.
    pub(super) fn hint_later(
        &mut self,
        around: TyAt,
        gap: TypeGap,
        look: impl FnOnce(TyAt) -> Look,
    ) -> TyAt {
        if self.unknowns_in(around).is_empty() {
            return self.hole(gap);
        }
        let hint = self.open();
        self.look_later(look(hint), gap, &[hint]);
        hint
    }

    /// Something that is known as soon as a part of `of` is. If all of it is known already, it stays as it is.
    pub(super) fn given_when_known(
        &mut self,
        of: &[TyAt],
        gap: TypeGap,
        look: impl FnOnce(TyAt) -> Look,
    ) -> TyAt {
        if of.iter().all(|ty| self.unknowns_in(*ty).is_empty()) {
            return self.hole(gap);
        }
        let given = self.open();
        let touches: Vec<_> = of.iter().copied().chain([given]).collect();
        self.look_later(look(given), gap, &touches);
        given
    }

    /// Says why it is not clear if it still is not.
    pub(super) fn look_again(&mut self, look: &Look) -> Found<Result<(), TypeGap>> {
        Ok(match look {
            Look::Method(at, place) => self.method_again(*at, place)?,
            Look::Value { of, ty, place } => match self.called(*of, *ty, place.args.len())? {
                Ok(callee) => {
                    self.called_again(callee, place)?;
                    Ok(())
                }
                Err(gap) => Err(gap),
            },
            Look::Hint {
                around,
                output,
                inputs,
            } => self.hint_again(*around, *output, inputs)?,
            Look::Field {
                of,
                name,
                ty,
                given,
            } => {
                let found = self.field(*of, *ty, *name)?;
                self.same_as(found, *given)
            }
            Look::Index { of, at, given } => {
                let found = self.indexed(*of, *at)?;
                self.same_as(found, *given)
            }
            Look::Unary { kind, of, given } => {
                let found = self.unary(*kind, *of)?;
                self.same_as(found, *given)
            }
            Look::Binary {
                id,
                left,
                right,
                given,
            } => self.binary_again(*id, *left, *right, *given)?,
            Look::Numbers {
                id,
                left,
                right,
                given,
            } => {
                let found = self.numbers(*id, *left, *right)?;
                self.same_as(found, *given)
            }
            Look::Each { over, given } => {
                let found = self.each(*over)?;
                self.same_as(found, *given)
            }
            Look::Pattern { id, ty, taken } => {
                let own = self.known(*ty)?;
                match self.is_withheld(own) {
                    true => Err(self.gap_of(own)),
                    false => {
                        self.pat(*id, own, *taken)?;
                        Ok(())
                    }
                }
            }
            Look::Apart { to, ty, places } => {
                let ty = self.known(*ty)?;
                match self.is_withheld(ty) {
                    true => Err(self.gap_of(ty)),
                    false => {
                        let mut found = Vec::new();
                        self.take_apart(*to, ty, &mut found)?;
                        for ((_, given), (_, ty)) in places.iter().zip(found) {
                            self.equal(*given, ty);
                        }
                        Ok(())
                    }
                }
            }
            Look::Constant { own, ty } => {
                let ty = self.known(*ty)?;
                match self.is_withheld(ty) {
                    true => Err(self.gap_of(ty)),
                    false => {
                        if self.is_number(*own) {
                            self.equal(*own, ty);
                        }
                        Ok(())
                    }
                }
            }
            Look::Closure {
                place,
                kind,
                params,
                given,
            } => self.closure_again(*place, *kind, params, *given)?,
            Look::Behind { of, around, inner } => self.behind_again(*of, *around, *inner)?,
            Look::Tuple { around, parts } => match self.shape(Some(*around))? {
                Some(ty) if self.is_unknown(ty) => Err(self.gap_of(ty)),
                Some(ty) if self.kind(ty) == Kind::Tuple => {
                    let types: Vec<_> = self.table.types(ty).collect();
                    if types.len() == parts.len() {
                        let pairs = parts.iter().zip(types);
                        pairs.for_each(|(own, ty)| self.equal(*own, ty));
                    }
                    Ok(())
                }
                _ => Ok(()),
            },
            Look::List { around, part } => match self.shape(Some(*around))? {
                Some(ty) if self.is_unknown(ty) => Err(self.gap_of(ty)),
                Some(ty) if matches!(self.kind(ty), Kind::Array | Kind::Slice) => {
                    let inner = self.inner(ty);
                    match self.shape(Some(inner))? {
                        Some(inner) if !self.is_unknown(inner) => {
                            self.equal(*part, inner);
                            Ok(())
                        }
                        // Then the parts say together what they are, and not each of them to the place.
                        _ => Err(TypeGap::Join),
                    }
                }
                _ => Err(TypeGap::Join),
            },
            Look::Shaped { ty, around } => match self.shape(Some(*around))? {
                Some(around) if self.is_withheld(around) => Err(self.gap_of(around)),
                Some(around) => {
                    if let Some(wanted) = self.tried(*ty, around, &[*ty]) {
                        self.equal(*ty, wanted[0]);
                    }
                    Ok(())
                }
                None => Ok(()),
            },
        })
    }

    fn same_as(&mut self, found: Result<TyAt, TypeGap>, given: TyAt) -> Result<(), TypeGap> {
        found.map(|found| self.equal(given, found))
    }

    fn method_again(&mut self, at: usize, place: &Place) -> Found<Result<(), TypeGap>> {
        let (id, of) = (self.calls[at].id, self.calls[at].of);
        let of = self.known_deep(of)?;
        let found = self.method_of(id, of)?;
        if let Some(found) = found.found {
            self.calls[at].found = found;
            self.calls[at].is_final = self.unknowns_in(of).is_empty();
        }
        Ok(match found.callee {
            Ok(callee) => {
                self.called_again(callee, place)?;
                Ok(())
            }
            Err(gap) => Err(gap),
        })
    }

    /// Now that it is known what is called: its arguments and what it gives are those that stood there.
    fn called_again(&mut self, callee: Callee, place: &Place) -> Found<()> {
        self.note_params(&place.args, callee.of);
        let inputs = match &callee.inputs {
            Some(inputs) if inputs.len() == place.inputs.len() => inputs.clone(),
            _ if place.inputs.is_empty() => Vec::new(),
            _ => {
                // As in [`Self::args`].
                let gap = TypeGap::Std;
                self.withhold(callee.output, &gap);
                let all = place.inputs.iter();
                all.for_each(|input| self.withhold(*input, &gap));
                Vec::new()
            }
        };
        let around = self.shape(place.around)?;
        let wanted = self.wanted_for(around, callee.output, &inputs);
        for (at, input) in inputs.iter().enumerate() {
            let own = match (&wanted, around) {
                (Some(wanted), Some(around)) => self.hinted(*input, wanted[at], around)?,
                _ => *input,
            };
            self.equal(place.inputs[at], own);
        }
        self.equal(place.given, callee.output);
        Ok(())
    }

    /// What an argument is converted to, if the result of the call says `wanted`.
    fn hinted(&mut self, input: TyAt, wanted: TyAt, around: TyAt) -> Found<TyAt> {
        Ok(match self.is_hint(wanted, around)? {
            Some(true) => input,
            Some(false) => {
                self.equal(input, wanted);
                wanted
            }
            None => {
                let gap = self.gap_of_part(wanted);
                self.withhold(input, &gap);
                input
            }
        })
    }

    /// See [`Expr::Ref`] in [`Self::expr`].
    fn behind_again(
        &mut self,
        of: ExprId,
        around: TyAt,
        inner: TyAt,
    ) -> Found<Result<(), TypeGap>> {
        let Some(around) = self.shape(Some(around))? else {
            return Ok(Ok(()));
        };
        let wanted = match self.kind(around) {
            Kind::Unknown(_) => return Ok(Err(self.gap_of(around))),
            Kind::Reference(_) | Kind::Pointer(_) => self.inner(around),
            _ => return Ok(Ok(())),
        };
        // A list only looks at the type of its parts, and `[x; 2]` not at a slice (`check_expr_repeat`).
        let has_size = match &self.code[of] {
            Expr::Array(_) => Some(true),
            _ if self.is_place(of) => Some(true),
            _ => self.has_size(wanted)?,
        };
        Ok(match (has_size, &self.code[of]) {
            (Some(true), _) => {
                self.equal(inner, wanted);
                Ok(())
            }
            (Some(false), Expr::Repeat { .. }) => Ok(()),
            (Some(false), _) => Err(TypeGap::Doubt(
                "what a value without a size asks".to_string(),
            )),
            (None, _) => Err(self.gap_of_part(wanted)),
        })
    }

    fn hint_again(
        &mut self,
        around: TyAt,
        output: TyAt,
        inputs: &[TyAt],
    ) -> Found<Result<(), TypeGap>> {
        let Some(around) = self.shape(Some(around))? else {
            return Ok(Ok(()));
        };
        if self.is_withheld(around) {
            return Ok(Err(self.gap_of(around)));
        }
        if let Some(wanted) = self.wanted_for(Some(around), output, inputs) {
            for (input, wanted) in inputs.iter().zip(wanted) {
                self.hinted(*input, wanted, around)?;
            }
        }
        Ok(Ok(()))
    }

    fn binary_again(
        &mut self,
        id: OperatorId,
        left: TyAt,
        right: TyAt,
        given: TyAt,
    ) -> Found<Result<(), TypeGap>> {
        let left = self.known_deep(left)?;
        if self.is_withheld(left) {
            return Ok(Err(self.gap_of(left)));
        }
        let found = match self.is_trait_first(id, left) {
            true => {
                let asked = self.ask_operator(id, left, right);
                self.operator_gives(id).or(asked)
            }
            // What the right side is has to be known first, and its conversion comes later in the list (R12).
            false => {
                let own = self.known(right)?;
                let is_open = self.is_unknown(own) && !self.is_number(own);
                let gap = match is_open {
                    true => Err(self.gap_of(own)),
                    false => self.numbers(id, left, right)?,
                };
                Some(match gap {
                    Ok(ty) => ty,
                    Err(gap) => self.numbers_later(id, (left, right), gap),
                })
            }
        };
        if let Some(found) = found {
            self.equal(given, found);
        }
        Ok(Ok(()))
    }

    fn closure_again(
        &mut self,
        place: TyAt,
        kind: TyAt,
        params: &[TyAt],
        given: TyAt,
    ) -> Found<Result<(), TypeGap>> {
        let (asked, gap) = self.asked_at(place)?;
        if let Some(gap) = gap {
            return Ok(Err(gap));
        }
        if let Some(asked) = asked.kind {
            let asked = self.table.builtin(asked.builtin());
            self.equal(kind, asked);
        }
        let inputs = asked.inputs.iter().filter(|own| own.len() == params.len());
        let inputs = inputs.flatten();
        let output = [given];
        let output = output.iter().zip(&asked.output);
        let types = params.iter().zip(inputs).chain(output);
        for (own, asked) in types {
            let asked = self.take(asked, &TypeGap::Written);
            self.equal(*own, asked);
        }
        Ok(Ok(()))
    }

    /// Gives the names in a pattern a type that is found later, and reads the values in it. `taken` is how far the code
    /// shows it: behind a `&` a name is surely a `&`, and behind a `&mut` there can be one more `&`.
    fn names_later(&mut self, id: PatId, taken: Taken, touches: &mut Vec<TyAt>) -> Found<()> {
        let code = self.code;
        match &code[id] {
            Pat::Bind { local, inner, .. } => {
                if self.meant.constants.contains(&id) {
                    return Ok(());
                }
                let number = code.number_of(*local);
                let ty = match self.locals[number] {
                    Some(ty) => ty,
                    None => {
                        if self.taking > 0 {
                            self.bound.push(*local);
                        }
                        let own = &code[*local];
                        let inner = self.open();
                        match taken {
                            _ if own.is_ref => self.table.reference(own.is_mut, inner),
                            Taken::Borrowed { is_mut: false } if !own.is_mut => {
                                self.table.reference(false, inner)
                            }
                            Taken::Borrowed { .. } | Taken::Moved => inner,
                        }
                    }
                };
                self.locals[number] = Some(ty);
                touches.push(ty);
                match inner {
                    Some(inner) => self.names_later(*inner, taken, touches),
                    None => Ok(()),
                }
            }
            Pat::TupleStruct(_, parts) | Pat::Tuple(parts) | Pat::Slice(parts) | Pat::Or(parts) => {
                let mut parts = parts.iter();
                parts.try_for_each(|part| self.names_later(*part, taken, touches))
            }
            Pat::Struct(_, parts) => {
                let mut parts = parts.iter();
                parts.try_for_each(|(_, part)| self.names_later(*part, taken, touches))
            }
            Pat::Ref(inner) => self.names_later(*inner, Taken::Moved, touches),
            Pat::Value(value) => self.constant_later(*value, touches),
            Pat::Range { start, end, .. } => {
                let mut ends = start.iter().chain(end);
                ends.try_for_each(|value| self.constant_later(*value, touches))
            }
            Pat::Typed(inner, own) => {
                let own = self.written(*own);
                self.pat(*inner, own, Taken::Moved)
            }
            Pat::Macro(call) => match code[*call].made {
                Expanded::Pat(made) => self.names_later(made, taken, touches),
                made => {
                    self.not_made(*call, made);
                    Ok(())
                }
            },
            Pat::Path(_) | Pat::Wild | Pat::Rest | Pat::Unread => Ok(()),
        }
    }

    fn constant_later(&mut self, id: ExprId, touches: &mut Vec<TyAt>) -> Found<()> {
        let is_name = match &self.code[id] {
            Expr::Path(path) => !self.meant.values.contains_key(path),
            _ => false,
        };
        let number = self.code.number_of(id);
        let ty = match self.exprs[number] {
            Some(ty) => ty,
            None if is_name => self.open(),
            None => self.free(id)?,
        };
        self.exprs[number] = Some(ty);
        touches.push(ty);
        Ok(())
    }

    /// Finds the places in the left side of a `=` that has a value of type `ty`, which ploke does not know.
    pub(super) fn apart_later(
        &mut self,
        to: ExprId,
        ty: TyAt,
        places: &mut Vec<(ExprId, TyAt)>,
    ) -> Found<()> {
        let gap = self.gap_of(ty);
        let mut found = Vec::new();
        self.places_in(to, &mut found);
        let touches: Vec<_> = found.iter().map(|(_, ty)| *ty).chain([ty]).collect();
        places.extend(&found);
        let look = Look::Apart {
            to,
            ty,
            places: found,
        };
        self.look_later(look, gap, &touches);
        Ok(())
    }

    /// In the order of [`Self::take_apart`].
    fn places_in(&mut self, to: ExprId, places: &mut Vec<(ExprId, TyAt)>) {
        let code = self.code;
        if !self.is_taken_apart(to) {
            let ty = self.open();
            places.push((to, ty));
            return;
        }
        let parts: Vec<_> = match &code[to] {
            Expr::Macro(call) => match code[*call].made {
                Expanded::Expr(made) => vec![made],
                _ => Vec::new(),
            },
            Expr::Struct { fields, .. } => fields.iter().map(|(_, part)| *part).collect(),
            Expr::Call(call) => code[*call].args.to_vec(),
            Expr::Tuple(parts) | Expr::Array(parts) => parts.to_vec(),
            _ => Vec::new(),
        };
        let is_rest = |id: &ExprId| {
            matches!(
                code[*id],
                Expr::Range {
                    start: None,
                    end: None,
                    ..
                }
            )
        };
        let parts = parts.into_iter().filter(|part| !is_rest(part));
        parts.for_each(|part| self.places_in(part, places));
    }

    /// For a pattern whose type `ty` ploke does not know: whether it looks through a `&`, and what its parts are.
    pub(super) fn pat_later(&mut self, id: PatId, ty: TyAt, taken: Taken) -> Found<()> {
        let mut touches = vec![ty];
        self.names_later(id, taken, &mut touches)?;
        let gap = self.gap_of(ty);
        self.look_later(Look::Pattern { id, ty, taken }, gap, &touches);
        Ok(())
    }
}
