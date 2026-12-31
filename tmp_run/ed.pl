use strict; undef $/;
sub edit { my ($f,@p)=@_; open F,$f or die; my $t=<F>; close F; while(@p){ my($a,$b)=splice @p,0,2; my $n=()=$t=~/\Q$a\E/g; die "$n in $f: ".substr($a,0,80) if $n!=1; $t=~s/\Q$a\E/$b/; } open F,">$f"; print F $t; close F; }
my $P="crates/ingest/syn_parser/src/resolve/type_resolution_v2/bodies";
edit("$P/types.rs",
"            Expr::Assign { to, value } => {
                let to = self.free(*to)?;
                self.expr_as(*value, to)?;
                unit
            }
","            Expr::Assign { to, value } => {
                self.assign(*to, *value)?;
                unit
            }
",
"    /// What a macro call in the place of a value is that makes none.
","    /// `to = value`. For rustc `(a, b) = value` is `let (x, y) = value; a = x; b = y;` (`lower_expr_assign`,
    /// `rustc_ast_lowering/src/expr.rs`), so there `a` and `b` say nothing to the value.
    fn assign(&mut self, to: ExprId, value: ExprId) -> Found<()> {
        if !self.is_taken_apart(to) {
            let to = self.free(to)?;
            self.expr_as(value, to)?;
            return Ok(());
        }
        let ty = match self.free(value)? {
            ty if self.kind(ty) == Kind::Never => self.never_comes(),
            ty => ty,
        };
        let mut places = Vec::new();
        self.take_apart(to, ty, &mut places)?;
        for (place, ty) in places {
            let to = self.free(place)?;
            self.coerce(ty, to)?;
        }
        Ok(())
    }

    /// Whether the left side of a `=` is read as a pattern.
    fn is_taken_apart(&self, to: ExprId) -> bool {
        match &self.code[to] {
            Expr::Tuple(_) | Expr::Array(_) | Expr::Struct { .. } | Expr::Underscore => true,
            // Nothing can be assigned to what a function gives.
            Expr::Call(call) => matches!(self.code[self.code[*call].callee], Expr::Path(_)),
            Expr::Macro(call) => match self.code[*call].made {
                Expanded::Expr(made) => self.is_taken_apart(made),
                _ => false,
            },
            _ => false,
        }
    }

    /// Finds the places in `to` that get a part of a `ty`. Such a pattern does not look through a `&`.
    fn take_apart(
        &mut self,
        to: ExprId,
        ty: TyAt,
        places: &mut Vec<(ExprId, TyAt)>,
    ) -> Found<()> {
        let code = self.code;
        if !self.is_taken_apart(to) {
            places.push((to, ty));
            return Ok(());
        }
        self.exprs[code.number_of(to)] = Some(ty);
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
        let ty = self.known(ty)?;
        let (parts, types) = match &code[to] {
            Expr::Macro(call) => {
                return match code[*call].made {
                    Expanded::Expr(made) => self.take_apart(made, ty, places),
                    _ => Ok(()),
                };
            }
            Expr::Struct { path, fields, .. } => {
                let types = self.fields_in(*path, ty)?;
                for (name, part) in fields {
                    let own = self.field_of(&types, code.text(*name));
                    self.take_apart(*part, own, places)?;
                }
                return Ok(());
            }
            Expr::Call(call) => {
                let call = &code[*call];
                let hole = self.hole(TypeGap::Callee);
                self.exprs[code.number_of(call.callee)] = Some(hole);
                let Expr::Path(path) = &code[call.callee] else {
                    return Ok(());
                };
                let types = self.fields_in(*path, ty)?;
                let types = types.map(|types| types.into_iter().map(|(_, ty)| ty).collect());
                (&call.args, types)
            }
            Expr::Tuple(parts) => {
                let has_rest = parts.iter().any(is_rest);
                (parts, self.types_of_tuple(ty, parts.len(), has_rest))
            }
            Expr::Array(parts) => {
                let types = match self.table.kind(ty) {
                    Kind::Slice | Kind::Array => Ok(vec![self.inner(ty); parts.len()]),
                    _ => Err(self.gap_of_part(ty)),
                };
                (parts, types)
            }
            _ => return Ok(()),
        };
        let rest = parts.iter().position(is_rest);
        for (at, part) in parts.iter().enumerate() {
            if Some(at) != rest {
                let own = self.type_of_part(&types, at, (rest, parts.len()));
                self.take_apart(*part, own, places)?;
            }
        }
        Ok(())
    }

    /// What a macro call in the place of a value is that makes none.
",
"                let has_rest = parts.iter().any(|part| matches!(code[*part], Pat::Rest));
                if self.is_open(ty) && !has_rest {
                    let types: Vec<_> = parts.iter().map(|_| self.open()).collect();
                    let own = self.table.tuple(types);
                    self.equal(ty, own);
                }
                let ty = self.head(ty);
                let types = match self.table.kind(ty) {
                    Kind::Tuple => Ok(self.table.types(ty).collect()),
                    _ => Err(self.gap_of_part(ty)),
                };
                self.parts(parts, types, taken)
","                let has_rest = parts.iter().any(|part| matches!(code[*part], Pat::Rest));
                let types = self.types_of_tuple(ty, parts.len(), has_rest);
                self.parts(parts, types, taken)
",
"        for (at, part) in parts.iter().enumerate() {
            let own = match (&types, rest) {
                (_, Some(rest)) if at == rest => continue,
                (Err(gap), _) => Some(self.hole(gap.clone())),
                // Counted from the end
                (Ok(types), Some(rest)) if at > rest => {
                    let at = (types.len() + at).checked_sub(parts.len());
                    at.and_then(|at| types.get(at).copied())
                }
                (Ok(types), _) => types.get(at).copied(),
            };
            let own = own.unwrap_or_else(|| self.hole(TypeGap::Missed));
            self.pat(*part, own, taken)?;
        }
        Ok(())
    }
","        for (at, part) in parts.iter().enumerate() {
            if Some(at) != rest {
                let own = self.type_of_part(&types, at, (rest, parts.len()));
                self.pat(*part, own, taken)?;
            }
        }
        Ok(())
    }

    /// The types in a tuple that a pattern with `count` parts takes apart.
    fn types_of_tuple(
        &mut self,
        ty: TyAt,
        count: usize,
        has_rest: bool,
    ) -> Result<Vec<TyAt>, TypeGap> {
        if self.is_open(ty) && !has_rest {
            let types: Vec<_> = (0..count).map(|_| self.open()).collect();
            let own = self.table.tuple(types);
            self.equal(ty, own);
        }
        let ty = self.head(ty);
        match self.table.kind(ty) {
            Kind::Tuple => Ok(self.table.types(ty).collect()),
            _ => Err(self.gap_of_part(ty)),
        }
    }

    /// The type of the part at `at` of `count`. `rest`: where the `..` is.
    fn type_of_part(
        &mut self,
        types: &Result<Vec<TyAt>, TypeGap>,
        at: usize,
        (rest, count): (Option<usize>, usize),
    ) -> TyAt {
        let own = match types {
            Err(gap) => return self.hole(gap.clone()),
            // Counted from the end
            Ok(types) if rest.is_some_and(|rest| at > rest) => {
                let at = (types.len() + at).checked_sub(count);
                at.and_then(|at| types.get(at).copied())
            }
            Ok(types) => types.get(at).copied(),
        };
        own.unwrap_or_else(|| self.hole(TypeGap::Missed))
    }
");
edit("$P/walk.rs",
"            Expr::Assign { to, value } => {
                self.expr(*to)?;
                self.expr(*value)
            }
","            Expr::Assign { to, value } => {
                self.taken_apart(*to)?;
                self.expr(*to)?;
                self.expr(*value)
            }
",
"    /// All of `runs` may run, or nothing: `1 + 2` calls no function.
","    /// `Pair(a, b) = pair;` takes a `Pair` apart, as a pattern does.
    fn taken_apart(&mut self, to: ExprId) -> Done {
        match &self.code[to] {
            Expr::Tuple(parts) | Expr::Array(parts) => self.all(parts, Self::taken_apart),
            Expr::Struct { fields, .. } => {
                self.all(fields, |walk, (_, part)| walk.taken_apart(part))
            }
            Expr::Call(call) => {
                let call = &self.code[*call];
                if let Expr::Path(path) = &self.code[call.callee]
                    && let Meaning::Leads(leads) =
                        self.scope.meaning(*path, UseKind::Pattern, Namespace::Value)?
                {
                    let own = self.scope.constructor(*path, &leads, Namespace::Value)?;
                    self.meant.constructors.insert(*path, own);
                }
                self.all(&call.args, Self::taken_apart)
            }
            _ => Ok(()),
        }
    }

    /// All of `runs` may run, or nothing: `1 + 2` calls no function.
");
edit("$P/types/infer.rs",
"        self.set(number, Part::Type(ty));
        Same::Yes
    }

    // ---- Conversions (R3) ----
","        // What can say the one that is withheld can say each part of it (R1).
        if self.unknowns.all[number as usize].state == State::Withheld {
            let gap = self.unknowns.all[number as usize].gap.clone();
            self.withhold(ty, &gap);
        }
        self.set(number, Part::Type(ty));
        Same::Yes
    }

    // ---- Conversions (R3) ----
",
"    /// No number in a goal that waits for something else is chosen (R6).
    fn withhold_numbers(&mut self) {
        let mut stopped = Vec::new();
        let waiting = std::mem::take(&mut self.unknowns.waiting);
","    /// No number in a goal that waits for something else is chosen (R6). Such a goal can say each unknown in it, and so
    /// what another goal waits for.
    fn withhold_numbers(&mut self) {
        while self.withhold_waiting() {}
    }

    /// Says whether something new is withheld.
    fn withhold_waiting(&mut self) -> bool {
        let mut stopped = Vec::new();
        let waiting = std::mem::take(&mut self.unknowns.waiting);
",
"        self.unknowns.waiting = waiting;
        for (all, gap) in stopped {
            for number in all {
                let kind = self.unknowns.all[number as usize].kind;
                if matches!(kind, VarKind::Int | VarKind::Float) {
                    self.withhold_one(number, &gap);
                }
            }
        }
    }
","        self.unknowns.waiting = waiting;
        let mut has_new = false;
        for (all, gap) in stopped {
            for number in all {
                has_new |= self.unknowns.all[number as usize].state == State::Open;
                self.withhold_one(number, &gap);
            }
        }
        has_new
    }
");
