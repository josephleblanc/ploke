//! Whether a `&T` that is converted to a `&T` has the same lifetime before and after. Then rustc adds nothing, and else `&*x`
//! (`coerce_to_ref`, `rustc_hir_typeck/src/coercion.rs`). Only what a closure takes depends on it: `x` or `*x`.
//!
//! rustc compares the lifetimes as they stand there, before it knows which are equal in the end. So the one of `x` is that
//! which was written for `x`, and a `let` without a type makes a new one. The other one is what the declaration says that `x`
//! is given to.

use super::*;
use crate::parser::code::{ItemKind, TypeRef};
use crate::resolve::impls::{AssocId, Life};

/// Where the type is declared that a value is converted to.
#[derive(Debug, Clone, Copy)]
pub(super) enum Wanted {
    /// A parameter of a function or method, by its place there. A `self` is the first one.
    Param(SchemeOf, usize),
    /// The same for a function in the code.
    Written(TypeRefId),
    /// A part of a tuple struct or variant.
    Part(PathId, usize),
    Field(PathId, Name),
    /// What a closure returns, or the type of a `let`.
    Said(TypeRefId),
    /// The right side of an operator, which an impl says.
    Operand,
}

/// The function that a [`Callee`] is.
#[derive(Debug, Clone, Copy)]
pub(super) enum Taker {
    /// The number of the parameter that the first argument is for.
    Declared(SchemeOf, usize),
    InCode(ItemAt),
    Made(PathId),
}

impl Typing<'_, '_, '_> {
    /// Notes where the types of the parameters are declared.
    pub(super) fn note_params(&mut self, args: &[ExprId], of: Option<Taker>) {
        let Some(of) = of else {
            return;
        };
        for (at, arg) in args.iter().enumerate() {
            let wanted = match of {
                Taker::Declared(of, first) => Some(Wanted::Param(of, first + at)),
                Taker::Made(path) => Some(Wanted::Part(path, at)),
                Taker::InCode(ItemAt(block, place)) => {
                    let item = &self.code[block].items[place];
                    let ItemKind::Function(own) = &item.kind else {
                        unreachable!("it was called");
                    };
                    let param = own.params.get(at).and_then(|param| param.ty);
                    param.map(Wanted::Written)
                }
            };
            if let Some(wanted) = wanted {
                self.wanted.insert(*arg, wanted);
            }
        }
    }

    /// Notes the type `written` for `id`, and for the end of the block that it is.
    pub(super) fn note_said(&mut self, id: ExprId, written: TypeRefId) {
        let code = self.code;
        let mut next = Some(id);
        while let Some(id) = next {
            self.wanted.insert(id, Wanted::Said(written));
            next = match &code[id] {
                Expr::Block(BlockKind::Plain | BlockKind::Unsafe, block) => {
                    match code[*block].statements.last() {
                        Some(Statement::Expr {
                            code,
                            end: StatementEnd::Value,
                        }) => Some(*code),
                        _ => None,
                    }
                }
                _ => None,
            };
        }
    }

    /// Notes that an impl for `left` says what `right` has to be, and no bound.
    pub(super) fn note_operand(&mut self, left: TyAt, right: ExprId) {
        let is_by_impl = matches!(
            self.kind(left),
            Kind::Reference(_) | Kind::Item(_) | Kind::Builtin(_)
        );
        if is_by_impl && !self.site.has_bounds_of_types() {
            self.wanted.insert(right, Wanted::Operand);
        }
    }

    /// Notes the lifetime of the name that a pattern is, by the type that is `written` there.
    pub(super) fn note_life(&mut self, pat: PatId, life: Life) {
        if let Pat::Bind {
            local, inner: None, ..
        } = &self.code[pat]
            && !self.code[*local].is_ref
        {
            self.lives.insert(*local, life);
        }
    }

    /// The lifetime of the `&` that is written in the code. `new`: what one without a name is.
    pub(super) fn life_written(&self, id: TypeRefId, new: Life) -> Life {
        let TypeRef::Ref { lifetime, .. } = &self.code[id] else {
            return Life::Unknown;
        };
        match lifetime.map(|name| self.code.text(name)) {
            Some("static") => Life::Static,
            Some(_) => Life::Given,
            None => new,
        }
    }

    /// The lifetime of what the value of `id` is converted to.
    pub(super) fn life_wanted(&self, id: ExprId) -> Found<Life> {
        let meant = self.meant;
        let Some(wanted) = self.wanted.get(&id) else {
            return Ok(Life::Unknown);
        };
        let of_part = |own: &Constructor, name: &str| {
            let of = (&own.of, own.variant.as_deref());
            Ok(match self.impls.life_of_field(of, name)? {
                Life::Given if own.is_itself => Life::New,
                Life::Given => Life::Unknown,
                life => life,
            })
        };
        match *wanted {
            Wanted::Param(of, at) => self.impls.life_of_param(of, at),
            // Each lifetime of a function is a new one where it is called.
            Wanted::Written(ty) => Ok(match self.life_written(ty, Life::New) {
                Life::Given => Life::New,
                life => life,
            }),
            // `impl PartialEq<&'static u8> for Lamp`, or `<&'b u8>` with a new one.
            Wanted::Operand => Ok(Life::StaticOrNew),
            Wanted::Said(ty) => Ok(self.life_written(ty, Life::New)),
            Wanted::Part(path, at) => match meant.values.get(&path) {
                Some(Ok(Named::Made { of, .. })) => of_part(of, &at.to_string()),
                _ => Ok(Life::Unknown),
            },
            Wanted::Field(path, name) => match meant.constructor(path) {
                Ok(own) => of_part(own, self.code.text(name)),
                Err(_) => Ok(Life::Unknown),
            },
        }
    }

    /// The lifetime of a name from around the closure, by what is written for it.
    pub(super) fn life_of_local(&self, id: LocalId) -> Life {
        self.lives.get(&id).copied().unwrap_or(Life::Unknown)
    }

    /// The lifetime of a field of a `ty`.
    pub(super) fn life_of_part(&mut self, ty: TyAt, name: &str) -> Found<Life> {
        let of = self.tree(ty);
        Ok(match self.impls.life_of_field((&of, None), name)? {
            Life::Given => Life::Unknown,
            life => life,
        })
    }

    /// The names of the parameters of the function whose code this is.
    pub(super) fn note_own_params(&mut self, params: &[(PatId, Ty)]) -> Found<()> {
        let of = match self.code.owner {
            BodyOwnerId::Function(id) => SchemeOf::Function(id),
            BodyOwnerId::Method(id) => SchemeOf::Assoc(AssocId::Method(id)),
            _ => return Ok(()),
        };
        for (at, (pat, _)) in params.iter().enumerate() {
            self.note_life(*pat, self.impls.life_in_param(of, at)?);
        }
        Ok(())
    }
}
