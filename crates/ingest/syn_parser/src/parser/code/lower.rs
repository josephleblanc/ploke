//! From the syntax of `syn` to [`Code`].
//!
//! The enums of `syn` can grow, so each `match` on one has a last arm. It makes an `Unread`, never nothing.

use std::collections::{HashMap, HashSet};

use proc_macro2::{Span, TokenStream, TokenTree};
use quote::ToTokens;
use syn::spanned::Spanned as _;

use super::ids::{Maker, Written};
use super::*;

use crate::parser::visitor::attribute_processing::should_include_item;
use crate::parser::visitor::cfg_evaluator::ActiveCfg;
use crate::parser::visitor::supported_syntax::known_foreign_item;

type Inputs = syn::punctuated::Punctuated<syn::FnArg, syn::Token![,]>;

pub(in crate::parser) struct Lowering<'a> {
    code: Code,
    ids: Maker,
    /// The number of each expression so far.
    numbers: HashMap<ExprId, usize>,
    /// Where the item starts.
    start: usize,
    active_cfg: &'a ActiveCfg,
    known: HashMap<Box<str>, Name>,
    /// Where the value of the pattern comes from that is being read.
    from: Origin,
}

impl<'a> Lowering<'a> {
    fn new(owner: BodyOwnerId, start: usize, active_cfg: &'a ActiveCfg) -> Self {
        Self {
            code: Code::unread(owner),
            ids: Maker::new(owner),
            numbers: HashMap::new(),
            start,

            active_cfg,
            known: HashMap::new(),
            from: Origin::Param,
        }
    }

    /// The code of a function that starts at `start` in its text.
    pub(in crate::parser) fn function(
        owner: BodyOwnerId,
        start: usize,
        active_cfg: &'a ActiveCfg,
        inputs: &Inputs,
        block: &syn::Block,
    ) -> Code {
        let mut lowering = Self::new(owner, start, active_cfg);
        lowering.code.params = lowering.params(inputs, false);
        let root = lowering.plain_block(block);
        lowering.finish(Root::Code(root))
    }

    /// The value of a const or static.
    pub(in crate::parser) fn value(
        owner: BodyOwnerId,
        start: usize,
        active_cfg: &'a ActiveCfg,
        value: &syn::Expr,
    ) -> Code {
        let mut lowering = Self::new(owner, start, active_cfg);
        let root = match value {
            syn::Expr::Block(value) => {
                let statements = value.block.stmts.iter();
                let code = statements.filter(|one| !matches!(one, syn::Stmt::Item(_)));
                let braces = value.block.brace_token.span;
                let (sign, whole) = lowering.inside(braces);
                let block = lowering.block_of(code, lowering.at(braces.close()));
                Root::ItemsInGraph(lowering.add(Expr::Block(BlockKind::Plain, block), sign, whole))
            }
            value => Root::Code(lowering.expr(value)),
        };
        lowering.finish(root)
    }

    fn finish(mut self, root: Root) -> Code {
        self.code.root = root;
        let code = &mut self.code;
        code.exprs.finish();
        code.pats.finish();
        code.locals.finish();
        code.types.finish();
        code.blocks.finish();
        code.paths.finish();
        code.calls.finish();
        code.method_calls.finish();
        code.operators.finish();
        code.loops.finish();
        code.macro_calls.finish();
        code.names.finish();
        self.code
    }

    fn is_active(&self, attributes: &[syn::Attribute]) -> bool {
        attributes.is_empty() || should_include_item(attributes, self.active_cfg)
    }

    fn keep<I: Part<Of: Written>>(&mut self, part: I::Of, place: I::Place) -> I {
        let id = self.ids.part(&part);
        I::list_mut(&mut self.code).push(id, part, place);
        id
    }

    fn add(&mut self, expr: Expr, sign: BodyPlace, whole: BodyPlace) -> ExprId {
        let id = match &expr {
            Expr::Call(call) => call.expr(),
            Expr::MethodCall(call) => call.expr(),
            Expr::Operator(operator) => operator.expr(),
            Expr::For(own) => own.expr(),
            other => self.ids.part(other),
        };
        self.numbers.insert(id, self.code.exprs.len());
        self.code.exprs.push(id, expr, ExprPlace { sign, whole });
        id
    }

    /// All of an expression that has been read.
    fn whole(&self, id: ExprId) -> BodyPlace {
        self.code.exprs.places[self.numbers[&id]].whole
    }

    fn operator(&mut self, kind: OperatorKind, of: ExprId, other: Option<ExprId>) -> Expr {
        Expr::Operator(self.keep(Operator { kind, of, other }, ()))
    }

    /// Reads a pattern whose value comes from `from`.
    fn pat_from(&mut self, from: Origin, pat: &syn::Pat) -> PatId {
        let around = std::mem::replace(&mut self.from, from);
        let pat = self.pat(pat);
        self.from = around;
        pat
    }

    fn name(&mut self, name: &syn::Ident) -> Name {
        self.word(&name.to_string())
    }

    fn word(&mut self, word: &str) -> Name {
        if let Some(name) = self.known.get(word) {
            return *name;
        }
        let name = self.keep(word.into(), ());

        self.known.insert(word.into(), name);
        name
    }

    fn label(&mut self, label: &Option<syn::Label>) -> Option<Name> {
        label.as_ref().map(|label| self.name(&label.name.ident))
    }

    fn at(&self, span: Span) -> BodyPlace {
        self.place(span, span)
    }

    /// From the start of one token to the end of another. `Spanned::span` would write out all tokens between them first,
    /// such as the arguments of a macro call.
    fn place(&self, first: Span, last: Span) -> BodyPlace {
        let both = first.join(last).expect("code is in one text");
        let range = both.byte_range();
        let byte = |at: usize| {
            let at = at.checked_sub(self.start);
            at.expect("the code of an item is inside of it") as u32
        };
        BodyPlace {
            start: byte(range.start),
            end: byte(range.end),
        }
    }

    /// `<Lamp as Shape>::Unit` or `a::b`, as one piece of code.
    fn place_of_path(&self, qself: Option<&syn::QSelf>, path: &syn::Path) -> BodyPlace {
        let start = match (qself, &path.leading_colon) {
            (Some(qself), _) => qself.lt_token.span,
            (None, Some(colons)) => colons.spans[0],
            (None, None) => first_name(path),
        };
        self.place(start, end_of_path(path))
    }

    fn place_of_macro(&self, call: &syn::Macro) -> BodyPlace {
        self.place(first_name(&call.path), call.delimiter.span().close())
    }

    /// `==` or `..=`, whose signs have a span each.
    fn sign(&self, spans: &[Span]) -> BodyPlace {
        self.place(spans[0], spans[spans.len() - 1])
    }

    /// Notes something that is not read. Syntax without tokens has no place, so it gets the start of the item.
    fn unread(&mut self, span: Span) -> BodyPlace {
        let place = match span.byte_range() {
            range if range.start >= self.start && !range.is_empty() => self.at(span),
            _ => BodyPlace { start: 0, end: 0 },
        };
        self.code.unread.push(place);
        place
    }

    /// Stands for tokens that the tree does not keep.
    fn text(&self, tokens: &impl ToTokens) -> Text {
        self.ids.text(&tokens.to_token_stream().to_string())
    }

    fn path(&mut self, qself: Option<&syn::QSelf>, path: &syn::Path) -> PathId {
        let start = match qself {
            None if path.leading_colon.is_some() => PathStart::Colons,
            None => PathStart::Names,
            Some(qself) => {
                let of = self.ty(&qself.ty);
                match qself.position {
                    0 => PathStart::Type(of),
                    names => PathStart::Trait {
                        of,
                        names: names as u32,
                    },
                }
            }
        };
        let mut names = Vec::with_capacity(path.segments.len());
        let mut args = Vec::new();
        for (at, segment) in path.segments.iter().enumerate() {
            names.push(self.name(&segment.ident));
            match &segment.arguments {
                syn::PathArguments::None => {}
                syn::PathArguments::AngleBracketed(own) => {
                    args.push((at as u32, Args::Angles(self.args(own))));
                }
                syn::PathArguments::Parenthesized(own) => {
                    let params = own.inputs.iter().map(|ty| self.ty(ty)).collect();
                    let output = self.output(&own.output);
                    args.push((at as u32, Args::Function { params, output }));
                }
            }
        }
        let place = self.place_of_path(qself, path);
        let path = Path {
            start,
            names: names.into(),
            args: (!args.is_empty()).then(|| args.into()),
        };
        self.keep(path, place)
    }

    fn args(&mut self, args: &syn::AngleBracketedGenericArguments) -> Box<[Arg]> {
        let mut found = Vec::with_capacity(args.args.len());
        for arg in &args.args {
            found.push(match arg {
                syn::GenericArgument::Lifetime(_) => continue,
                syn::GenericArgument::Type(ty) => Arg::Type(self.ty(ty)),
                syn::GenericArgument::Const(value) => Arg::Const(self.expr(value)),
                syn::GenericArgument::AssocType(own) => {
                    Arg::IsType(self.name(&own.ident), self.ty(&own.ty))
                }
                syn::GenericArgument::AssocConst(own) => {
                    Arg::IsConst(self.name(&own.ident), self.expr(&own.value))
                }
                syn::GenericArgument::Constraint(own) => {
                    Arg::Has(self.name(&own.ident), self.traits(&own.bounds))
                }
                other => {
                    self.unread(other.span());
                    Arg::Unread(self.text(other))
                }
            });
        }
        found.into()
    }

    /// The traits of bounds. Lifetimes and `?Sized` name none.
    fn traits<'t>(
        &mut self,
        bounds: impl IntoIterator<Item = &'t syn::TypeParamBound>,
    ) -> Box<[PathId]> {
        let traits = bounds.into_iter().filter_map(|bound| match bound {
            syn::TypeParamBound::Trait(own) => {
                let is_plain = matches!(own.modifier, syn::TraitBoundModifier::None);
                is_plain.then(|| self.path(None, &own.path))
            }
            syn::TypeParamBound::Lifetime(_) | syn::TypeParamBound::PreciseCapture(_) => None,
            other => {
                self.unread(other.span());
                None
            }
        });
        traits.collect()
    }

    fn output(&mut self, output: &syn::ReturnType) -> Option<TypeRefId> {
        match output {
            syn::ReturnType::Default => None,
            syn::ReturnType::Type(_, ty) => Some(self.ty(ty)),
        }
    }

    fn ty(&mut self, ty: &syn::Type) -> TypeRefId {
        let ty = match ty {
            syn::Type::Paren(ty) => return self.ty(&ty.elem),
            syn::Type::Group(ty) => return self.ty(&ty.elem),
            syn::Type::Path(ty) => TypeRef::Path(self.path(ty.qself.as_ref(), &ty.path)),
            syn::Type::Reference(ty) => TypeRef::Ref {
                is_mut: ty.mutability.is_some(),
                of: self.ty(&ty.elem),
            },
            syn::Type::Ptr(ty) => TypeRef::Pointer {
                is_mut: ty.mutability.is_some(),
                of: self.ty(&ty.elem),
            },
            syn::Type::Tuple(ty) => TypeRef::Tuple(ty.elems.iter().map(|ty| self.ty(ty)).collect()),
            syn::Type::Slice(ty) => TypeRef::Slice(self.ty(&ty.elem)),
            syn::Type::Array(ty) => TypeRef::Array {
                of: self.ty(&ty.elem),
                len: self.expr(&ty.len),
            },
            syn::Type::BareFn(ty) => TypeRef::Function {
                params: ty.inputs.iter().map(|input| self.ty(&input.ty)).collect(),
                output: self.output(&ty.output),
            },
            syn::Type::TraitObject(ty) => TypeRef::Dyn(self.traits(&ty.bounds)),
            syn::Type::ImplTrait(ty) => TypeRef::Impl(self.traits(&ty.bounds)),
            syn::Type::Never(_) => TypeRef::Never,
            syn::Type::Infer(_) => TypeRef::Infer,
            syn::Type::Macro(ty) => TypeRef::Macro(self.call_of_macro(&ty.mac)),
            other => {
                self.unread(other.span());
                TypeRef::Unread(self.text(other))
            }
        };
        self.keep(ty, ())
    }

    fn exprs<'e>(&mut self, all: impl IntoIterator<Item = &'e syn::Expr>) -> Box<[ExprId]> {
        let active = all.into_iter().filter_map(|code| {
            let is_active = self.is_active(attributes_of(code));
            is_active.then(|| self.expr(code))
        });
        active.collect()
    }

    fn maybe(&mut self, code: Option<&Box<syn::Expr>>) -> Option<ExprId> {
        code.map(|code| self.expr(code))
    }

    fn block(&mut self, kind: BlockKind, before: Option<Span>, block: &syn::Block) -> ExprId {
        let braces = block.brace_token.span;
        let whole = self.place(before.unwrap_or(braces.open()), braces.close());
        let own = self.block_of(&block.stmts, self.at(braces.close()));
        self.add(Expr::Block(kind, own), self.at(braces.open()), whole)
    }

    fn plain_block(&mut self, block: &syn::Block) -> ExprId {
        self.block(BlockKind::Plain, None, block)
    }

    /// Each arm gives what the expression is, the sign that says so, and all of the expression.
    fn expr(&mut self, code: &syn::Expr) -> ExprId {
        let (code, sign, whole) = match code {
            syn::Expr::Paren(own) => {
                let inner = self.expr(&own.expr);
                // As in rustc, they are part of what is in them
                let place = self.place(own.paren_token.span.open(), own.paren_token.span.close());
                self.code.exprs.places[self.numbers[&inner]].whole = place;

                return inner;
            }
            syn::Expr::Group(own) => return self.expr(&own.expr),
            syn::Expr::Lit(own) => return self.literal(&own.lit),
            syn::Expr::Macro(own) => return self.macro_call(&own.mac),
            syn::Expr::Block(own) => {
                let label = self.label(&own.label);
                let kind = label.map_or(BlockKind::Plain, BlockKind::Labeled);
                let before = own.label.as_ref().map(|label| label.name.span());
                return self.block(kind, before, &own.block);
            }
            syn::Expr::Unsafe(own) => {
                return self.block(BlockKind::Unsafe, Some(own.unsafe_token.span), &own.block);
            }
            syn::Expr::Async(own) => {
                let is_move = own.capture.is_some();
                let start = Some(own.async_token.span);
                return self.block(BlockKind::Async { is_move }, start, &own.block);
            }
            syn::Expr::Const(own) => {
                return self.block(BlockKind::Const, Some(own.const_token.span), &own.block);
            }
            syn::Expr::TryBlock(own) => {
                return self.block(BlockKind::Try, Some(own.try_token.span), &own.block);
            }
            syn::Expr::Path(own) => {
                let path = self.path(own.qself.as_ref(), &own.path);
                let place = self.place_of_path(own.qself.as_ref(), &own.path);
                (Expr::Path(path), place, place)
            }
            syn::Expr::If(own) => {
                let condition = self.expr(&own.cond);
                let then = self.plain_block(&own.then_branch);
                let other = self.maybe(own.else_branch.as_ref().map(|(_, other)| other));
                let sign = self.at(own.if_token.span);
                let whole = self.to(sign, other.unwrap_or(then));
                let code = Expr::If {
                    condition,
                    then,
                    other,
                };
                (code, sign, whole)
            }
            syn::Expr::Let(own) => {
                let value = self.expr(&own.expr);
                let pat = self.pat_from(Origin::Value(value), &own.pat);
                let sign = self.at(own.let_token.span);
                (Expr::Let { pat, value }, sign, self.to(sign, value))
            }
            syn::Expr::Loop(own) => {
                let label = self.label(&own.label);
                let body = self.plain_block(&own.body);
                let sign = self.at(own.loop_token.span);
                let whole = self.to(self.after_label(&own.label, sign), body);
                (Expr::Loop { label, body }, sign, whole)
            }
            syn::Expr::While(own) => {
                let label = self.label(&own.label);
                let condition = self.expr(&own.cond);
                let body = self.plain_block(&own.body);
                let sign = self.at(own.while_token.span);
                let whole = self.to(self.after_label(&own.label, sign), body);
                let code = Expr::While {
                    label,
                    condition,
                    body,
                };
                (code, sign, whole)
            }
            syn::Expr::ForLoop(own) => {
                let label = self.label(&own.label);
                let over = self.expr(&own.expr);
                let pat = self.pat_from(Origin::PartOf(over), &own.pat);
                let body = self.plain_block(&own.body);
                let sign = self.at(own.for_token.span);
                let whole = self.to(self.after_label(&own.label, sign), body);
                let own = For {
                    label,
                    pat,
                    over,
                    body,
                };
                (Expr::For(self.keep(own, ())), sign, whole)
            }
            syn::Expr::Match(own) => {
                let of = self.expr(&own.expr);
                let arms = own.arms.iter().filter_map(|arm| {
                    self.is_active(&arm.attrs).then(|| Arm {
                        pat: self.pat_from(Origin::Value(of), &arm.pat),
                        guard: self.maybe(arm.guard.as_ref().map(|(_, guard)| guard)),
                        body: self.expr(&arm.body),
                    })
                });
                let arms = arms.collect();
                let sign = own.match_token.span;
                let whole = self.place(sign, own.brace_token.span.close());
                (Expr::Match { of, arms }, self.at(sign), whole)
            }
            syn::Expr::Call(own) => {
                let callee = self.expr(&own.func);
                let args = self.exprs(&own.args);
                let call = self.keep(Call { callee, args }, ());

                let whole = self.from(callee, own.paren_token.span.close());
                let sign = self.at(own.paren_token.span.open());
                (Expr::Call(call), sign, whole)
            }
            syn::Expr::MethodCall(own) => {
                let of = self.expr(&own.receiver);
                let name = self.name(&own.method);
                let types = own.turbofish.as_ref().map(|args| self.args(args));
                let args = self.exprs(&own.args);
                let call = MethodCall {
                    of,
                    name,
                    types,
                    args,
                };
                let call = Expr::MethodCall(self.keep(call, ()));
                let whole = self.from(of, own.paren_token.span.close());
                (call, self.at(own.method.span()), whole)
            }
            syn::Expr::Struct(own) => {
                let path = self.path(own.qself.as_ref(), &own.path);
                let fields = own.fields.iter().filter_map(|field| {
                    let is_active = self.is_active(&field.attrs);
                    is_active.then(|| (self.member(&field.member), self.expr(&field.expr)))
                });
                let fields = fields.collect();
                let rest = self.maybe(own.rest.as_ref());
                let sign = self.place_of_path(own.qself.as_ref(), &own.path);

                let whole = BodyPlace {
                    start: sign.start,
                    ..self.at(own.brace_token.span.close())
                };
                (Expr::Struct { path, fields, rest }, sign, whole)
            }
            syn::Expr::Field(own) => {
                let of = self.expr(&own.base);
                let name = self.member(&own.member);
                let sign = match &own.member {
                    syn::Member::Named(name) => name.span(),
                    syn::Member::Unnamed(number) => number.span,
                };
                (Expr::Field { of, name }, self.at(sign), self.from(of, sign))
            }
            syn::Expr::Index(own) => {
                let (of, index) = (self.expr(&own.expr), self.expr(&own.index));
                let code = self.operator(OperatorKind::Index, of, Some(index));
                let whole = self.from(of, own.bracket_token.span.close());
                (code, self.at(own.bracket_token.span.open()), whole)
            }
            syn::Expr::Unary(own) => {
                let of = self.expr(&own.expr);
                let (kind, sign) = match own.op {
                    syn::UnOp::Deref(sign) => (Some(OperatorKind::Deref), sign.span),
                    syn::UnOp::Not(sign) => (Some(OperatorKind::Not), sign.span),
                    syn::UnOp::Neg(sign) => (Some(OperatorKind::Neg), sign.span),
                    _ => (None, own.op.span()),
                };
                let code = match kind {
                    Some(kind) => self.operator(kind, of, None),
                    None => {
                        self.unread(sign);
                        Expr::Unread(self.text(own))
                    }
                };

                let sign = self.at(sign);
                (code, sign, self.to(sign, of))
            }
            syn::Expr::Binary(own) => {
                let (left, right) = (self.expr(&own.left), self.expr(&own.right));
                let code = match (&own.op, binary(&own.op)) {
                    (syn::BinOp::And(_), _) => Expr::Lazy(LazyOp::And, left, right),
                    (syn::BinOp::Or(_), _) => Expr::Lazy(LazyOp::Or, left, right),
                    (_, Some(kind)) => self.operator(kind, left, Some(right)),
                    (_, None) => {
                        self.unread(own.op.span());
                        Expr::Unread(self.text(own))
                    }
                };

                (code, self.at(own.op.span()), self.between(left, right))
            }
            syn::Expr::Assign(own) => {
                let (to, value) = (self.expr(&own.left), self.expr(&own.right));
                let whole = self.between(to, value);
                (
                    Expr::Assign { to, value },
                    self.at(own.eq_token.span),
                    whole,
                )
            }
            syn::Expr::Reference(own) => {
                let of = self.expr(&own.expr);
                let sign = self.at(own.and_token.span);
                let code = Expr::Ref {
                    is_mut: own.mutability.is_some(),
                    is_raw: false,
                    of,
                };
                (code, sign, self.to(sign, of))
            }
            syn::Expr::RawAddr(own) => {
                let of = self.expr(&own.expr);
                let sign = self.at(own.and_token.span);
                let code = Expr::Ref {
                    is_mut: matches!(own.mutability, syn::PointerMutability::Mut(_)),
                    is_raw: true,
                    of,
                };
                (code, sign, self.to(sign, of))
            }
            syn::Expr::Cast(own) => {
                let (of, to) = (self.expr(&own.expr), self.ty(&own.ty));
                let whole = self.from(of, own.ty.span());
                (Expr::Cast { of, to }, self.at(own.as_token.span), whole)
            }
            syn::Expr::Closure(own) => {
                let params = own.inputs.iter().map(|input| match input {
                    syn::Pat::Type(input) => Param {
                        pat: self.pat_from(Origin::Param, &input.pat),
                        ty: Some(self.ty(&input.ty)),
                    },
                    input => Param {
                        pat: self.pat_from(Origin::Param, input),
                        ty: None,
                    },
                });
                let params = params.collect();
                let output = self.output(&own.output);
                let body = self.expr(&own.body);
                let sign = own.or1_token.span;
                let before = [
                    own.lifetimes.as_ref().map(|own| own.for_token.span),
                    own.constness.map(|own| own.span),
                    own.movability.map(|own| own.span),
                    own.asyncness.map(|own| own.span),
                    own.capture.map(|own| own.span),
                ];
                let start = before.into_iter().flatten().next().unwrap_or(sign);
                let whole = self.to(self.at(start), body);
                let code = Expr::Closure(Box::new(Closure {
                    params,
                    output,
                    is_async: own.asyncness.is_some(),
                    is_move: own.capture.is_some(),
                    body,
                }));
                (code, self.at(sign), whole)
            }
            syn::Expr::Tuple(own) => {
                let parts = self.exprs(&own.elems);
                let (sign, whole) = self.inside(own.paren_token.span);
                (Expr::Tuple(parts), sign, whole)
            }
            syn::Expr::Array(own) => {
                let parts = self.exprs(&own.elems);
                let (sign, whole) = self.inside(own.bracket_token.span);
                (Expr::Array(parts), sign, whole)
            }
            syn::Expr::Repeat(own) => {
                let (value, len) = (self.expr(&own.expr), self.expr(&own.len));
                let (sign, whole) = self.inside(own.bracket_token.span);
                (Expr::Repeat { value, len }, sign, whole)
            }
            syn::Expr::Range(own) => {
                let (has_end, sign) = match &own.limits {
                    syn::RangeLimits::HalfOpen(dots) => (false, self.sign(&dots.spans)),
                    syn::RangeLimits::Closed(dots) => (true, self.sign(&dots.spans)),
                };
                let (start, end) = (self.maybe(own.start.as_ref()), self.maybe(own.end.as_ref()));
                let whole = BodyPlace {
                    start: start.map_or(sign.start, |start| self.whole(start).start),
                    end: end.map_or(sign.end, |end| self.whole(end).end),
                };
                let code = Expr::Range {
                    start,
                    end,
                    has_end,
                };
                (code, sign, whole)
            }
            syn::Expr::Try(own) => {
                let of = self.expr(&own.expr);
                let code = self.operator(OperatorKind::Try, of, None);
                let sign = own.question_token.span;
                (code, self.at(sign), self.from(of, sign))
            }
            syn::Expr::Await(own) => {
                let of = self.expr(&own.base);
                let code = self.operator(OperatorKind::Await, of, None);
                let sign = own.await_token.span;
                (code, self.at(sign), self.from(of, sign))
            }
            syn::Expr::Return(own) => {
                let value = self.maybe(own.expr.as_ref());
                let sign = self.at(own.return_token.span);
                let whole = value.map_or(sign, |value| self.to(sign, value));
                (Expr::Return(value), sign, whole)
            }
            syn::Expr::Break(own) => {
                let label = own.label.as_ref().map(|label| self.name(&label.ident));
                let value = self.maybe(own.expr.as_ref());
                let sign = self.at(own.break_token.span);
                let whole = match (value, &own.label) {
                    (Some(value), _) => self.to(sign, value),
                    (None, Some(label)) => self.place(own.break_token.span, label.span()),
                    (None, None) => sign,
                };
                (Expr::Break { label, value }, sign, whole)
            }
            syn::Expr::Continue(own) => {
                let label = own.label.as_ref().map(|label| self.name(&label.ident));
                let sign = own.continue_token.span;
                let end = own.label.as_ref().map_or(sign, |label| label.span());
                (
                    Expr::Continue { label },
                    self.at(sign),
                    self.place(sign, end),
                )
            }
            syn::Expr::Yield(own) => {
                let value = self.maybe(own.expr.as_ref());
                let sign = self.at(own.yield_token.span);
                let whole = value.map_or(sign, |value| self.to(sign, value));
                (Expr::Yield(value), sign, whole)
            }
            syn::Expr::Infer(own) => {
                let place = self.at(own.underscore_token.span);
                (Expr::Underscore, place, place)
            }
            other => {
                let place = self.unread(other.span());

                (Expr::Unread(self.text(other)), place, place)
            }
        };
        self.add(code, sign, whole)
    }

    /// From `start` to the end of `last`.
    fn to(&self, start: BodyPlace, last: ExprId) -> BodyPlace {
        BodyPlace {
            end: self.whole(last).end,

            ..start
        }
    }

    /// From the start of `first` to `end`.
    fn from(&self, first: ExprId, end: Span) -> BodyPlace {
        BodyPlace {
            start: self.whole(first).start,

            ..self.at(end)
        }
    }

    fn between(&self, first: ExprId, last: ExprId) -> BodyPlace {
        self.to(self.whole(first), last)
    }

    fn after_label(&self, label: &Option<syn::Label>, sign: BodyPlace) -> BodyPlace {
        match label {
            Some(label) => self.at(label.name.span()),
            None => sign,
        }
    }

    /// The first sign and all of `( .. )` or `[ .. ]`.
    fn inside(&self, signs: proc_macro2::extra::DelimSpan) -> (BodyPlace, BodyPlace) {
        let whole = self.place(signs.open(), signs.close());
        (self.at(signs.open()), whole)
    }

    fn call_of_macro(&mut self, call: &syn::Macro) -> MacroCallId {
        let path = self.path(None, &call.path);
        let written = self.text(&call.tokens);
        self.keep(MacroCall { path, written }, self.place_of_macro(call))
    }

    fn macro_call(&mut self, call: &syn::Macro) -> ExprId {
        let place = self.place_of_macro(call);
        let call = self.call_of_macro(call);
        self.add(Expr::Macro(call), place, place)
    }

    fn member(&mut self, member: &syn::Member) -> Name {
        match member {
            syn::Member::Named(name) => self.name(name),
            syn::Member::Unnamed(number) => self.word(&number.index.to_string()),
        }
    }

    fn literal(&mut self, literal: &syn::Lit) -> ExprId {
        let code = match literal {
            syn::Lit::Str(own) => Literal::Text(self.word(&own.value())),
            syn::Lit::ByteStr(own) => Literal::Bytes(self.text(own)),
            syn::Lit::CStr(own) => Literal::CText(self.text(own)),

            syn::Lit::Byte(own) => Literal::Byte(own.value()),
            syn::Lit::Char(own) => Literal::Char(own.value()),
            syn::Lit::Int(own) => Literal::Int {
                digits: self.word(own.base10_digits()),
                suffix: self.suffix(own.suffix()),
            },
            syn::Lit::Float(own) => Literal::Float {
                digits: self.word(own.base10_digits()),
                suffix: self.suffix(own.suffix()),
            },
            syn::Lit::Bool(own) => Literal::Bool(own.value),
            other => {
                self.unread(other.span());
                Literal::Unread(self.text(other))
            }
        };
        let place = self.at(literal.span());
        self.add(Expr::Literal(code), place, place)
    }

    fn suffix(&mut self, suffix: &str) -> Option<Name> {
        (!suffix.is_empty()).then(|| self.word(suffix))
    }

    fn local(&mut self, name: Name, is_ref: bool, is_mut: bool) -> LocalId {
        let local = Local {
            name,
            is_ref,
            is_mut,
            from: self.from,
        };
        self.keep(local, ())
    }

    fn pats<'p>(&mut self, all: impl IntoIterator<Item = &'p syn::Pat>) -> Box<[PatId]> {
        all.into_iter().map(|pat| self.pat(pat)).collect()
    }

    fn pat(&mut self, pat: &syn::Pat) -> PatId {
        let (pat, place) = match pat {
            syn::Pat::Paren(own) => return self.pat(&own.pat),
            syn::Pat::Ident(own) => {
                let name = self.name(&own.ident);
                let (is_ref, is_mut) = (own.by_ref.is_some(), own.mutability.is_some());
                let inner = own.subpat.as_ref().map(|(_, inner)| self.pat(inner));
                let is_plain = !is_ref && !is_mut && inner.is_none();
                let bind = Pat::Bind {
                    local: self.local(name, is_ref, is_mut),
                    is_plain,
                    inner,
                };
                (bind, self.at(own.ident.span()))
            }
            syn::Pat::Path(own) => (
                Pat::Path(self.path(own.qself.as_ref(), &own.path)),
                self.place_of_path(own.qself.as_ref(), &own.path),
            ),
            syn::Pat::TupleStruct(own) => (
                Pat::TupleStruct(
                    self.path(own.qself.as_ref(), &own.path),
                    self.pats(&own.elems),
                ),
                self.place_of_path(own.qself.as_ref(), &own.path),
            ),
            syn::Pat::Struct(own) => {
                let path = self.path(own.qself.as_ref(), &own.path);
                let fields = own.fields.iter().filter_map(|field| {
                    let is_active = self.is_active(&field.attrs);
                    is_active.then(|| (self.member(&field.member), self.pat(&field.pat)))
                });
                let pat = Pat::Struct(path, fields.collect());
                (pat, self.place_of_path(own.qself.as_ref(), &own.path))
            }
            syn::Pat::Tuple(own) => (
                Pat::Tuple(self.pats(&own.elems)),
                self.at(own.paren_token.span.open()),
            ),
            syn::Pat::Slice(own) => (
                Pat::Slice(self.pats(&own.elems)),
                self.at(own.bracket_token.span.open()),
            ),
            syn::Pat::Or(own) => {
                let mut signs = Vec::new();
                let cases = own.cases.iter().map(|case| {
                    let case = self.pat(case);
                    signs.extend(self.code.pats.places.last());
                    case
                });
                (Pat::Or(cases.collect()), signs[0])
            }

            syn::Pat::Reference(own) => (Pat::Ref(self.pat(&own.pat)), self.at(own.and_token.span)),
            syn::Pat::Lit(own) => (Pat::Value(self.literal(&own.lit)), self.at(own.lit.span())),
            syn::Pat::Const(own) => {
                let start = Some(own.const_token.span);
                let value = self.block(BlockKind::Const, start, &own.block);
                (Pat::Value(value), self.whole(value))
            }
            syn::Pat::Range(own) => {
                let (has_end, place) = match &own.limits {
                    syn::RangeLimits::HalfOpen(dots) => (false, self.sign(&dots.spans)),
                    syn::RangeLimits::Closed(dots) => (true, self.sign(&dots.spans)),
                };
                let range = Pat::Range {
                    start: self.maybe(own.start.as_ref()),
                    end: self.maybe(own.end.as_ref()),
                    has_end,
                };

                (range, place)
            }
            syn::Pat::Type(own) => {
                let (pat, ty) = (self.pat(&own.pat), self.ty(&own.ty));
                (Pat::Typed(pat, ty), self.at(own.colon_token.span))
            }
            syn::Pat::Wild(own) => (Pat::Wild, self.at(own.underscore_token.span)),
            syn::Pat::Rest(own) => (Pat::Rest, self.sign(&own.dot2_token.spans)),
            syn::Pat::Macro(own) => (
                Pat::Macro(self.call_of_macro(&own.mac)),
                self.place_of_macro(&own.mac),
            ),
            other => {
                let place = self.unread(other.span());
                (Pat::Unread(self.text(other)), place)
            }
        };
        self.keep(pat, place)
    }

    fn params(&mut self, inputs: &Inputs, has_types: bool) -> Box<[Param]> {
        let params = inputs.iter().filter_map(|input| match input {
            syn::FnArg::Receiver(own) => {
                let name = self.word("self");
                let place = self.at(own.self_token.span);
                let local = Local {
                    name,
                    is_ref: false,
                    is_mut: own.mutability.is_some() && own.reference.is_none(),
                    from: Origin::Param,
                };
                let bind = Pat::Bind {
                    local: self.keep(local, ()),
                    is_plain: false,
                    inner: None,
                };
                Some(Param {
                    pat: self.keep(bind, place),

                    ty: has_types.then(|| self.ty(&own.ty)),
                })
            }
            syn::FnArg::Typed(own) => self.is_active(&own.attrs).then(|| Param {
                pat: self.pat_from(Origin::Param, &own.pat),
                ty: has_types.then(|| self.ty(&own.ty)),
            }),
        });
        params.collect()
    }

    fn block_of<'s>(
        &mut self,
        all: impl IntoIterator<Item = &'s syn::Stmt>,
        end: BodyPlace,
    ) -> BlockId {
        let mut statements = Vec::new();
        let (mut items, mut imports, mut made_names) = (Vec::new(), Vec::new(), Vec::new());
        let mut written = Vec::new();
        for statement in all {
            if let syn::Stmt::Item(item) = statement {
                written.push(self.text(item));
            }
            match statement {
                syn::Stmt::Local(own) => {
                    if !self.is_active(&own.attrs) {
                        continue;
                    }
                    let init = own.init.as_ref();
                    let value = self.maybe(init.map(|init| &init.expr));
                    let from = value.map_or(Origin::Later, Origin::Value);
                    let (pat, ty) = match &own.pat {
                        syn::Pat::Type(own) => {
                            (self.pat_from(from, &own.pat), Some(self.ty(&own.ty)))
                        }
                        pat => (self.pat_from(from, pat), None),
                    };
                    let other = init.and_then(|init| init.diverge.as_ref());
                    statements.push(Statement::Let {
                        pat,
                        ty,
                        value,
                        other: self.maybe(other.map(|(_, other)| other)),
                    });
                }
                syn::Stmt::Item(syn::Item::Use(own)) => {
                    if self.is_active(&own.attrs) {
                        let has_colons = own.leading_colon.is_some();
                        self.imports(&own.tree, has_colons, &mut Vec::new(), &mut imports);
                    }
                }
                syn::Stmt::Item(syn::Item::Macro(own)) => {
                    if self.is_active(&own.attrs) {
                        self.words(own.mac.tokens.clone(), &mut made_names);
                        if own.ident.is_none() {
                            statements.push(Statement::Expr {
                                code: self.macro_call(&own.mac),
                                is_value: false,
                            });
                        }
                    }
                }
                syn::Stmt::Item(item) => items.extend(self.item(item)),
                syn::Stmt::Expr(code, end) => {
                    if self.is_active(attributes_of(code)) {
                        statements.push(Statement::Expr {
                            code: self.expr(code),
                            is_value: end.is_none(),
                        });
                    }
                }
                syn::Stmt::Macro(own) => {
                    if self.is_active(&own.attrs) {
                        self.words(own.mac.tokens.clone(), &mut made_names);
                        statements.push(Statement::Expr {
                            code: self.macro_call(&own.mac),
                            is_value: own.semi_token.is_none(),
                        });
                    }
                }
            }
        }
        let mut seen = HashSet::new();
        made_names.retain(|name| seen.insert(*name));

        let block = Block {
            items: items.into(),
            imports: imports.into(),
            statements: statements.into(),
            made_names: made_names.into(),
            written: written.into(),
        };
        self.keep(block, end)
    }

    fn words(&mut self, tokens: TokenStream, found: &mut Vec<Name>) {
        for token in tokens {
            match token {
                TokenTree::Ident(name) => found.push(self.name(&name)),
                TokenTree::Group(group) => self.words(group.stream(), found),
                TokenTree::Punct(_) | TokenTree::Literal(_) => {}
            }
        }
    }

    fn imports(
        &mut self,
        tree: &syn::UseTree,
        has_colons: bool,
        path: &mut Vec<Name>,
        found: &mut Vec<Import>,
    ) {
        let known = path.len();
        let brings = match tree {
            syn::UseTree::Path(own) => {
                path.push(self.name(&own.ident));
                self.imports(&own.tree, has_colons, path, found);
                path.truncate(known);
                return;
            }
            syn::UseTree::Group(own) => {
                for tree in &own.items {
                    self.imports(tree, has_colons, path, found);
                }
                return;
            }
            syn::UseTree::Name(own) => match path.last() {
                Some(last) if own.ident == "self" => Brings::Name(*last),
                _ => {
                    let name = self.name(&own.ident);
                    path.push(name);
                    Brings::Name(name)
                }
            },
            syn::UseTree::Rename(own) => {
                if own.ident != "self" || path.is_empty() {
                    path.push(self.name(&own.ident));
                }
                match own.rename == "_" {
                    true => Brings::Nameless,
                    false => Brings::Name(self.name(&own.rename)),
                }
            }
            syn::UseTree::Glob(_) => Brings::All,
        };
        found.push(Import {
            has_colons,
            path: path[..].into(),
            brings,
        });
        path.truncate(known);
    }

    fn generics(&mut self, generics: &syn::Generics) -> Generics {
        let (mut params, mut bounds) = (Vec::new(), Vec::new());
        for param in &generics.params {
            match param {
                syn::GenericParam::Type(own) => {
                    let name = self.name(&own.ident);
                    params.push(name);
                    for of_trait in self.traits(&own.bounds) {
                        let path = Path {
                            start: PathStart::Names,
                            names: [name].into(),
                            args: None,
                        };
                        let path = self.keep(path, self.at(own.ident.span()));
                        bounds.push((self.keep(TypeRef::Path(path), ()), of_trait));
                    }
                }
                syn::GenericParam::Const(own) => params.push(self.name(&own.ident)),
                syn::GenericParam::Lifetime(_) => {}
            }
        }
        let clauses = generics.where_clause.iter();
        for clause in clauses.flat_map(|own| &own.predicates) {
            match clause {
                syn::WherePredicate::Type(own) => {
                    let ty = self.ty(&own.bounded_ty);
                    let traits = self.traits(&own.bounds);
                    bounds.extend(traits.into_iter().map(|of_trait| (ty, of_trait)));
                }
                syn::WherePredicate::Lifetime(_) => {}
                other => {
                    self.unread(other.span());
                }
            }
        }
        Generics {
            params: params.into(),
            bounds: bounds.into(),
        }
    }

    fn fields<'f>(&mut self, all: impl IntoIterator<Item = &'f syn::Field>) -> Box<[TypeRefId]> {
        let fields = all.into_iter().filter_map(|field| {
            let is_active = self.is_active(&field.attrs);
            is_active.then(|| self.ty(&field.ty))
        });
        fields.collect()
    }

    fn inner_function(
        &mut self,
        signature: &syn::Signature,
        block: Option<&syn::Block>,
    ) -> ItemKind {
        ItemKind::Function(Function {
            params: self.params(&signature.inputs, true),
            output: self.output(&signature.output),
            body: block.map(|block| self.plain_block(block)),
        })
    }

    /// `None` if a `cfg` leaves it out.
    fn named(
        &mut self,
        attributes: &[syn::Attribute],
        name: &syn::Ident,
        generics: Option<&syn::Generics>,
        kind: impl FnOnce(&mut Self) -> ItemKind,
    ) -> Option<Item> {
        self.is_active(attributes).then(|| Item {
            name: Some(self.name(name)),
            generics: generics.map_or_else(Generics::default, |own| self.generics(own)),
            kind: kind(self),
        })
    }

    /// Imports and macros are read in [`Self::block_of`].
    fn item(&mut self, item: &syn::Item) -> Option<Item> {
        match item {
            syn::Item::Const(own) => {
                self.named(&own.attrs, &own.ident, Some(&own.generics), |lowering| {
                    ItemKind::Value {
                        ty: lowering.ty(&own.ty),
                        value: Some(lowering.expr(&own.expr)),
                    }
                })
            }
            syn::Item::Static(own) => {
                self.named(&own.attrs, &own.ident, None, |lowering| ItemKind::Value {
                    ty: lowering.ty(&own.ty),
                    value: Some(lowering.expr(&own.expr)),
                })
            }
            syn::Item::Fn(own) => {
                let generics = Some(&own.sig.generics);
                self.named(&own.attrs, &own.sig.ident, generics, |lowering| {
                    lowering.inner_function(&own.sig, Some(&own.block))
                })
            }
            syn::Item::Struct(own) => {
                self.named(&own.attrs, &own.ident, Some(&own.generics), |lowering| {
                    ItemKind::Struct {
                        fields: lowering.fields(&own.fields),
                        is_value: !matches!(own.fields, syn::Fields::Named(_)),
                    }
                })
            }
            syn::Item::Union(own) => {
                self.named(&own.attrs, &own.ident, Some(&own.generics), |lowering| {
                    ItemKind::Union {
                        fields: lowering.fields(&own.fields.named),
                    }
                })
            }
            syn::Item::Enum(own) => {
                let generics = Some(&own.generics);
                self.named(&own.attrs, &own.ident, generics, |lowering| {
                    lowering.variants(own.variants.iter())
                })
            }
            syn::Item::Type(own) => {
                self.named(&own.attrs, &own.ident, Some(&own.generics), |lowering| {
                    ItemKind::Type {
                        ty: Some(lowering.ty(&own.ty)),
                    }
                })
            }
            syn::Item::Trait(own) => {
                self.named(&own.attrs, &own.ident, Some(&own.generics), |lowering| {
                    let items = own.items.iter();
                    ItemKind::Trait {
                        above: lowering.traits(&own.supertraits),
                        items: items.filter_map(|item| lowering.trait_item(item)).collect(),
                    }
                })
            }
            syn::Item::Impl(own) => self.is_active(&own.attrs).then(|| Item {
                name: None,
                generics: self.generics(&own.generics),
                kind: {
                    let of_trait = own.trait_.as_ref();
                    let items = own.items.iter();
                    ItemKind::Impl {
                        of_trait: of_trait.map(|(_, path, _)| self.path(None, path)),
                        of: self.ty(&own.self_ty),
                        items: items.filter_map(|item| self.impl_item(item)).collect(),
                    }
                },
            }),
            syn::Item::ExternCrate(own) => {
                let name = own.rename.as_ref().map_or(&own.ident, |(_, name)| name);
                self.named(&own.attrs, name, None, |lowering| ItemKind::ExternCrate {
                    path: lowering.name(&own.ident),
                })
            }
            syn::Item::Mod(own) => self.named(&own.attrs, &own.ident, None, |_| ItemKind::Module),
            syn::Item::ForeignMod(own) => self.is_active(&own.attrs).then(|| {
                let names = own.items.iter().filter_map(|item| self.foreign_name(item));
                Item {
                    kind: ItemKind::Foreign(names.collect()),
                    ..Item::unread()
                }
            }),
            other => {
                self.unread(other.span());
                Some(Item::unread())
            }
        }
    }

    fn variants<'v>(&mut self, all: impl Iterator<Item = &'v syn::Variant>) -> ItemKind {
        let (mut variants, mut fields, mut values) = (Vec::new(), Vec::new(), Vec::new());
        for variant in all {
            if self.is_active(&variant.attrs) {
                variants.push(self.name(&variant.ident));
                fields.extend(self.fields(&variant.fields));
                let value = variant.discriminant.as_ref();
                values.extend(value.map(|(_, value)| self.expr(value)));
            }
        }
        ItemKind::Enum {
            variants: variants.into(),
            fields: fields.into(),
            values: values.into(),
        }
    }

    /// `None` if a `cfg` leaves it out.
    fn foreign_name(&mut self, item: &syn::ForeignItem) -> Option<Option<Name>> {
        let known = known_foreign_item(item);
        let (attributes, name) = match known.as_ref().map(|(item, _)| item) {
            Some(syn::ForeignItem::Fn(own)) => (&own.attrs, &own.sig.ident),
            Some(syn::ForeignItem::Static(own)) => (&own.attrs, &own.ident),
            Some(syn::ForeignItem::Type(own)) => (&own.attrs, &own.ident),
            _ => {
                self.unread(item.span());
                return Some(None);
            }
        };

        self.is_active(attributes).then(|| Some(self.name(name)))
    }

    fn trait_item(&mut self, item: &syn::TraitItem) -> Option<Item> {
        match item {
            syn::TraitItem::Const(own) => {
                self.named(&own.attrs, &own.ident, Some(&own.generics), |lowering| {
                    let value = own.default.as_ref();
                    ItemKind::Value {
                        ty: lowering.ty(&own.ty),
                        value: value.map(|(_, value)| lowering.expr(value)),
                    }
                })
            }
            syn::TraitItem::Fn(own) => {
                let generics = Some(&own.sig.generics);
                self.named(&own.attrs, &own.sig.ident, generics, |lowering| {
                    lowering.inner_function(&own.sig, own.default.as_ref())
                })
            }
            syn::TraitItem::Type(own) => {
                self.named(&own.attrs, &own.ident, Some(&own.generics), |lowering| {
                    let ty = own.default.as_ref();
                    ItemKind::Type {
                        ty: ty.map(|(_, ty)| lowering.ty(ty)),
                    }
                })
            }
            other => {
                self.unread(other.span());
                Some(Item::unread())
            }
        }
    }

    fn impl_item(&mut self, item: &syn::ImplItem) -> Option<Item> {
        match item {
            syn::ImplItem::Const(own) => {
                self.named(&own.attrs, &own.ident, Some(&own.generics), |lowering| {
                    ItemKind::Value {
                        ty: lowering.ty(&own.ty),
                        value: Some(lowering.expr(&own.expr)),
                    }
                })
            }
            syn::ImplItem::Fn(own) => {
                let generics = Some(&own.sig.generics);
                self.named(&own.attrs, &own.sig.ident, generics, |lowering| {
                    lowering.inner_function(&own.sig, Some(&own.block))
                })
            }
            syn::ImplItem::Type(own) => {
                self.named(&own.attrs, &own.ident, Some(&own.generics), |lowering| {
                    ItemKind::Type {
                        ty: Some(lowering.ty(&own.ty)),
                    }
                })
            }
            other => {
                self.unread(other.span());
                Some(Item::unread())
            }
        }
    }
}

impl Item {
    fn unread() -> Self {
        Self {
            name: None,
            generics: Generics::default(),
            kind: ItemKind::Unread,
        }
    }
}

fn binary(op: &syn::BinOp) -> Option<OperatorKind> {
    use syn::BinOp::*;
    Some(match op {
        Add(_) => OperatorKind::Math(MathOp::Add),
        Sub(_) => OperatorKind::Math(MathOp::Sub),
        Mul(_) => OperatorKind::Math(MathOp::Mul),
        Div(_) => OperatorKind::Math(MathOp::Div),
        Rem(_) => OperatorKind::Math(MathOp::Rem),
        BitXor(_) => OperatorKind::Math(MathOp::BitXor),
        BitAnd(_) => OperatorKind::Math(MathOp::BitAnd),
        BitOr(_) => OperatorKind::Math(MathOp::BitOr),
        Shl(_) => OperatorKind::Math(MathOp::Shl),
        Shr(_) => OperatorKind::Math(MathOp::Shr),
        AddAssign(_) => OperatorKind::MathAssign(MathOp::Add),
        SubAssign(_) => OperatorKind::MathAssign(MathOp::Sub),
        MulAssign(_) => OperatorKind::MathAssign(MathOp::Mul),
        DivAssign(_) => OperatorKind::MathAssign(MathOp::Div),
        RemAssign(_) => OperatorKind::MathAssign(MathOp::Rem),
        BitXorAssign(_) => OperatorKind::MathAssign(MathOp::BitXor),
        BitAndAssign(_) => OperatorKind::MathAssign(MathOp::BitAnd),
        BitOrAssign(_) => OperatorKind::MathAssign(MathOp::BitOr),
        ShlAssign(_) => OperatorKind::MathAssign(MathOp::Shl),
        ShrAssign(_) => OperatorKind::MathAssign(MathOp::Shr),
        Eq(_) => OperatorKind::Equal(true),
        Ne(_) => OperatorKind::Equal(false),
        Lt(_) => OperatorKind::Order(OrderOp::Less),
        Le(_) => OperatorKind::Order(OrderOp::LessEqual),
        Gt(_) => OperatorKind::Order(OrderOp::Greater),
        Ge(_) => OperatorKind::Order(OrderOp::GreaterEqual),
        _ => return None,
    })
}

fn first_name(path: &syn::Path) -> Span {
    let first = path.segments.first();
    first.map_or_else(Span::call_site, |first| first.ident.span())
}

fn end_of_path(path: &syn::Path) -> Span {
    let Some(last) = path.segments.last() else {
        return Span::call_site();
    };
    match &last.arguments {
        syn::PathArguments::None => last.ident.span(),
        syn::PathArguments::AngleBracketed(arguments) => arguments.gt_token.span,
        syn::PathArguments::Parenthesized(arguments) => arguments.span(),
    }
}

/// None for syntax that `syn` does not read, whose attributes are part of it.
fn attributes_of(code: &syn::Expr) -> &[syn::Attribute] {
    macro_rules! attributes {
        ($($kind:ident)+) => {
            match code {
                $(syn::Expr::$kind(code) => &code.attrs,)+
                _ => &[],
            }
        };
    }
    attributes!(
        Array Assign Async Await Binary Block Break Call Cast Closure Const Continue Field ForLoop Group If Index Infer
        Let Lit Loop Macro Match MethodCall Paren Path Range RawAddr Reference Repeat Return Struct Try TryBlock Tuple
        Unary Unsafe While Yield
    )
}
