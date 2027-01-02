//! From the syntax of `syn` to [`Code`].
//!
//! The enums of `syn` can grow, so each `match` on one has a last arm. It makes an `Unread`, never nothing.

use ploke_mbe::{DerivePath, Edition, is_reserved};
use proc_macro2::{Delimiter, Ident, Spacing, Span, TokenStream, TokenTree};
use quote::ToTokens;
use std::collections::{HashMap, HashSet};
use syn::spanned::Spanned as _;
use syn::visit::{self, Visit};

use super::ids::{IsExpr, Maker};
use super::*;
use crate::parser::visitor::attribute_processing::{
    AttributePath, can_be_macro, can_change_code, extract_cfg_strings,
};
use crate::parser::visitor::cfg_attr::{is_by_script, with_active};
use crate::parser::visitor::cfg_evaluator::ActiveCfg;
use crate::parser::visitor::supported_syntax::known_foreign_item;

mod made;
pub(in crate::parser) use made::{
    BlockImport, EXTERN_CRATE, InnerStep, Link, LinkKind, MadeItem, Mark, OpenCall, OpenCode,
};
use made::{Made, Stands};
pub(in crate::parser) use made::{OpenMaker, OpenMakers};

type Inputs = syn::punctuated::Punctuated<syn::FnArg, syn::Token![,]>;

pub(in crate::parser) struct Lowering<'a> {
    code: Code,
    ids: Maker,
    /// The macro calls so far, for the expansion.
    open: OpenCode,
    /// The last of [`OpenCode::links`] at this place.
    here: Link,
    /// For code that a macro call has made.
    made: Made,
    /// The number of each expression so far.
    numbers: HashMap<ExprId, usize>,
    /// Where the item starts.
    start: usize,
    active_cfg: &'a ActiveCfg,
    /// Whether the package has edition 2015.
    in_2015: bool,
    known: HashMap<Box<str>, Name>,
    /// Where the value of the pattern comes from that is being read.
    from: Origin,
    /// The first of [`Code::attributes`] in the text that is being read.
    first_attribute: usize,
    /// Whether the items that are read get nodes.
    has_nodes: bool,
    inner: Vec<InnerStep>,
}

/// Whether `impl` or a macro call stands in the tokens.
pub(in crate::parser) fn can_have_impl(tokens: TokenStream) -> bool {
    calls_without_impl(tokens).is_none_or(|calls| !calls.is_empty())
}

/// The same for the text of an item that a macro gets. The attributes of the item are calls that count for themselves.
pub(in crate::parser) fn item_can_have_impl(tokens: TokenStream) -> bool {
    calls_in_item(tokens).is_none_or(|calls| !calls.is_empty())
}

/// The same for an attribute, where a macro can also read a string as code: `#[tokio::test(crate = "a::<{ .. }>")]`. Code with
/// an impl has a block.
pub(in crate::parser) fn argument_can_have_impl(tokens: TokenStream) -> bool {
    can_have_impl(tokens.clone()) || has_block(tokens)
}

fn has_block(tokens: TokenStream) -> bool {
    tokens.into_iter().any(|token| match token {
        TokenTree::Group(group) => has_block(group.stream()),
        TokenTree::Literal(text) => syn::parse2::<syn::LitStr>(TokenTree::from(text).into())
            .is_ok_and(|text| text.value().contains('{')),
        _ => false,
    })
}

/// The same for what a derive gets: an item, whose attributes it can read in both ways.
pub(in crate::parser) fn derived_can_have_impl(item: TokenStream) -> bool {
    fn in_attributes(tokens: TokenStream) -> bool {
        let tokens: Vec<_> = tokens.into_iter().collect();
        tokens.iter().enumerate().any(|(at, token)| match token {
            TokenTree::Group(group) if is_attribute(&tokens, at) => {
                let first = group.stream().into_iter().next();
                let is_doc = matches!(first, Some(TokenTree::Ident(name)) if name == "doc");
                !is_doc && has_block(group.stream())
            }
            TokenTree::Group(group) => in_attributes(group.stream()),
            _ => false,
        })
    }
    item_can_have_impl(item.clone()) || in_attributes(item)
}

/// Whether the token is the `[..]` of `#[..]` or `#![..]`.
fn is_attribute(tokens: &[TokenTree], at: usize) -> bool {
    let is_sign = |back: usize, wanted| {
        let sign = at.checked_sub(back).map(|at| &tokens[at]);
        matches!(sign, Some(TokenTree::Punct(sign)) if sign.as_char() == wanted)
    };
    let is_bracket =
        matches!(&tokens[at], TokenTree::Group(group) if group.delimiter() == Delimiter::Bracket);
    is_bracket && (is_sign(1, '#') || is_sign(1, '!') && is_sign(2, '#'))
}

/// The path of each macro call in the tokens, at any depth, and the byte where it starts. `::name!` has an empty name in front.
/// `None` if `impl` stands there, or an attribute that can be a macro: a derive too can make any impl.
pub(crate) fn calls_without_impl(tokens: TokenStream) -> Option<Vec<(Vec<String>, usize)>> {
    calls_in(tokens, false)
}

/// The same for an item, but for the attributes on it and its parts.
pub(crate) fn calls_in_item(tokens: TokenStream) -> Option<Vec<(Vec<String>, usize)>> {
    calls_in(tokens, true)
}

fn calls_in(tokens: TokenStream, is_item: bool) -> Option<Vec<(Vec<String>, usize)>> {
    let tokens: Vec<_> = tokens.into_iter().collect();
    let sign = |at: usize| match &tokens[at] {
        TokenTree::Punct(sign) => Some((sign.as_char(), sign.spacing())),
        _ => None,
    };
    // `break 'a !b` is no call of `a!`: a lifetime is one token for rustc, and two here.
    let is_lifetime = |at: usize| at > 0 && matches!(sign(at - 1), Some(('\'', _)));
    // `if !a` is no call of `if!`. A word that only later editions reserve stays, as it can be a macro in this one.
    let name_at = |at: usize| match &tokens[at] {
        TokenTree::Ident(name) if !is_lifetime(at) => {
            Some(name.to_string()).filter(|name| !is_reserved(name, Edition::E2015))
        }
        _ => None,
    };
    let mut calls = Vec::new();
    for (at, token) in tokens.iter().enumerate() {
        match token {
            TokenTree::Ident(name) if name == "impl" => return None,
            TokenTree::Group(group) if is_attribute(&tokens, at) => {
                let attribute = syn::parse2::<syn::Meta>(group.stream());
                if !is_item && attribute.map_or(true, |attribute| can_be_macro(&attribute)) {
                    return None;
                }
                calls.extend(calls_without_impl(group.stream())?);
            }
            TokenTree::Group(group) => calls.extend(calls_in(group.stream(), is_item)?),
            TokenTree::Punct(_) if sign(at) == Some(('!', Spacing::Alone)) => {
                let mut path = Vec::new();
                let mut start = at;
                while start > 0
                    && let Some(name) = name_at(start - 1)
                {
                    path.insert(0, name);
                    start -= 1;
                    let is_below = start > 1
                        && matches!(sign(start - 1), Some((':', _)))
                        && sign(start - 2) == Some((':', Spacing::Joint));
                    if !is_below {
                        break;
                    }
                    start -= 2;
                    if start == 0 || name_at(start - 1).is_none() {
                        path.insert(0, String::new());
                        break;
                    }
                }
                if !path.is_empty() {
                    calls.push((path, tokens[start].span().byte_range().start));
                }
            }
            _ => {}
        }
    }
    Some(calls)
}

impl<'a> Lowering<'a> {
    /// Of the package: its conditions, and whether it has edition 2015.
    fn new(
        owner: BodyOwnerId,
        start: usize,
        (active_cfg, in_2015): (&'a ActiveCfg, bool),
        code: TokenStream,
    ) -> Self {
        Self {
            code: Code::unread(owner),
            ids: Maker::new(owner, start, code),
            open: OpenCode::default(),
            here: Link::default(),
            made: Made::default(),
            numbers: HashMap::new(),
            start,
            active_cfg,
            in_2015,
            known: HashMap::new(),
            from: Origin::Param,
            first_attribute: 0,
            has_nodes: false,
            inner: Vec::new(),
        }
    }

    /// The code of a function that starts at `start` in its text. `has_nodes`: the items in it get nodes, and
    /// the steps that come with the code have them.
    pub(in crate::parser) fn function(
        owner: BodyOwnerId,
        start: usize,
        package: (&'a ActiveCfg, bool),
        inputs: &Inputs,
        block: &syn::Block,
        item: Option<MadeItem>,
        has_nodes: bool,
    ) -> (Code, OpenCode, Vec<InnerStep>) {
        let code = quote::quote!(#inputs #block);
        let mut lowering = Self::new(owner, start, package, code);
        lowering.has_nodes = has_nodes;
        let end = block.brace_token.span.close().byte_range().end;
        lowering.stand_in(item, end, |declared| {
            inputs.iter().for_each(|input| declared.visit_fn_arg(input));
            declared.visit_block(block);
        });
        let mut attributes = Attributes::new(has_nodes);
        inputs
            .iter()
            .for_each(|input| attributes.visit_fn_arg(input));
        attributes.visit_block(block);
        lowering.attributes(attributes);
        lowering.code.params = lowering.params(inputs, false);

        let root = lowering.plain_block(block);
        lowering.finish(Root::Code(root))
    }

    /// The value of a const or static.
    pub(in crate::parser) fn value(
        owner: BodyOwnerId,
        start: usize,
        package: (&'a ActiveCfg, bool),
        value: &syn::Expr,
        item: Option<MadeItem>,
        has_nodes: bool,
    ) -> (Code, OpenCode, Vec<InnerStep>) {
        let mut lowering = Self::new(owner, start, package, value.to_token_stream());
        lowering.has_nodes = has_nodes;
        let end = value.span().byte_range().end;
        lowering.stand_in(item, end, |declared| declared.visit_expr(value));
        let mut attributes = Attributes::new(has_nodes);
        // The visitor itself goes through the items of a block that is the value of a const or static. The constants of an impl
        // or trait are no place for nodes, so the items in theirs are those of any code.
        let is_visited = matches!(owner, BodyOwnerId::Const(_) | BodyOwnerId::Static(_));
        if let syn::Expr::Block(value) = value
            && is_visited
        {
            // The graph has a call for each of these, and code for what is in the items
            let statements = value.block.stmts.iter();
            let in_graph = statements.filter(|one| matches!(one, syn::Stmt::Item(_)));
            let mut own = Attributes::new(false);
            in_graph.for_each(|item| own.visit_stmt(item));
            attributes.no_macros = own.seen;
        }
        attributes.visit_expr(value);
        lowering.attributes(attributes);
        let root = match value {
            syn::Expr::Block(value) if is_visited => {
                // The items are not in the tree. An import holds in all of the block. A macro holds below its text, and a module
                // can have one with `#[macro_use]`.
                let has_macros = |one: &syn::Stmt| {
                    matches!(
                        one,
                        syn::Stmt::Item(syn::Item::Macro(_) | syn::Item::Mod(_))
                    )
                };
                match value.block.stmts.iter().any(has_macros) {
                    true => lowering.link(LinkKind::Unknown),
                    false => lowering.link_block(&value.block.stmts.iter().collect::<Vec<_>>()),
                }
                let statements = value.block.stmts.iter();
                let code = statements.filter(|one| !matches!(one, syn::Stmt::Item(_)));
                let braces = value.block.brace_token.span;
                let (sign, whole) = lowering.inside(braces);
                let block = lowering.block_of(code, braces);

                Root::ItemsInGraph(lowering.add(Expr::Block(BlockKind::Plain, block), sign, whole))
            }
            value => Root::Code(lowering.expr(value)),
        };
        lowering.finish(root)
    }

    fn finish(mut self, root: Root) -> (Code, OpenCode, Vec<InnerStep>) {
        self.code.root = root;
        self.sort();
        (self.code, self.open, self.inner)
    }

    fn sort(&mut self) {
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
        code.macro_rules.finish();
        code.names.finish();
        code.hidden.finish();
    }

    /// Notes what is not. So each part is asked for once.
    fn is_active(&mut self, attributes: &[syn::Attribute]) -> bool {
        let mut added = attributes.iter();
        if let Some(open) = added.find(|one| is_by_script(one, self.active_cfg)) {
            let place = self.at_some(span_of(open));
            self.code.in_one.push(place);
        }
        let mut conditions = attributes.iter().filter(|one| one.path().is_ident("cfg"));
        let Some(first) = conditions.next() else {
            return true;
        };
        let conditions = extract_cfg_strings(attributes);
        let is_active = self.active_cfg.includes(&conditions);
        if !is_active {
            self.code.left_out.push(LeftOut {
                place: self.at_some(span_of(first)),
                conditions: conditions.iter().map(|one| one.as_str().into()).collect(),
            });
        }
        // Nobody knows whether another `let` with its name is there instead, so what is left out counts here too
        let is_open = self.active_cfg.is_by_script(&conditions);
        let is_in_all = self.active_cfg.builds(&conditions) == self.active_cfg.all_builds();
        if is_open || is_active && !is_in_all {
            let place = self.at_some(span_of(first));
            self.code.in_one.push(place);
        }
        is_active
    }

    fn attributes(&mut self, found: Attributes) {
        self.first_attribute = self.code.attributes.len();
        let all = found.all.into_iter().map(|(span, attribute)| Attribute {
            place: self.at_some(span),
            ..attribute
        });
        let all: Vec<_> = all.collect();
        self.code.attributes.extend(all);
    }

    /// `at` is all of the part.
    fn keep<I: Part<Place = ()>>(&mut self, at: BodyPlace, part: I::Of) -> I {
        let id = self.ids.part(at);
        I::list_mut(&mut self.code).push(id, part, ());
        id
    }

    /// The same for a part whose place in the tree is all of it.
    fn keep_at<I: Part<Place = BodyPlace>>(&mut self, at: BodyPlace, part: I::Of) -> I {
        let id = self.ids.part(at);
        I::list_mut(&mut self.code).push(id, part, at);
        id
    }

    fn add(&mut self, expr: Expr, sign: BodyPlace, whole: BodyPlace) -> ExprId {
        let id = self.ids.part(whole);
        self.push(id, expr, sign, whole)
    }

    /// A call, which has the ID of its expression.
    fn call<I: IsExpr>(
        &mut self,
        call: I::Of,
        expr: impl Fn(I) -> Expr,
        sign: BodyPlace,
        whole: BodyPlace,
    ) -> ExprId {
        let id = self.ids.part(whole);
        let own = I::of(id);
        I::list_mut(&mut self.code).push(own, call, ());
        self.push(id, expr(own), sign, whole)
    }

    fn push(&mut self, id: ExprId, expr: Expr, sign: BodyPlace, whole: BodyPlace) -> ExprId {
        self.numbers.insert(id, self.code.exprs.len());

        self.code.exprs.push(id, expr, ExprPlace { sign, whole });
        id
    }

    /// All of an expression that has been read.
    fn whole(&self, id: ExprId) -> BodyPlace {
        self.code.exprs.places[self.numbers[&id]].whole
    }

    fn operator(&mut self, operator: Operator, sign: BodyPlace, whole: BodyPlace) -> ExprId {
        self.call(operator, Expr::Operator, sign, whole)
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
        let name = self.ids.word(word);
        self.code.names.push(name, word.into(), ());

        self.known.insert(word.into(), name);
        name
    }

    fn label(&mut self, label: &Option<syn::Label>) -> Option<Name> {
        label
            .as_ref()
            .map(|label| self.local_name(&label.name.ident))
    }

    fn at(&self, span: Span) -> BodyPlace {
        self.place(span, span)
    }

    /// What stands nowhere in the text counts for the start of it.
    fn at_some(&self, span: Option<Span>) -> BodyPlace {
        span.map_or(BodyPlace { start: 0, end: 0 }, |span| self.at(span))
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

    fn path(&mut self, qself: Option<&syn::QSelf>, path: &syn::Path) -> PathId {
        let front = self.front(path.leading_colon);
        let start = match qself {
            None => PathStart::Names(front),
            Some(qself) => {
                let of = self.ty(&qself.ty);
                match qself.position {
                    0 => PathStart::Type(of),
                    names => PathStart::Trait {
                        of,
                        front,
                        names: names as u32,
                    },
                }
            }
        };
        let mut names = Vec::with_capacity(path.segments.len());
        let mut args = Vec::new();
        for (at, segment) in path.segments.iter().enumerate() {
            // A local name, if it is the only one
            names.push(match (qself, path.segments.len()) {
                (None, 1) if path.leading_colon.is_none() => self.local_name(&segment.ident),
                _ => self.name(&segment.ident),
            });
            match &segment.arguments {
                syn::PathArguments::None => {}
                syn::PathArguments::AngleBracketed(own) => {
                    args.push((at as u32, Args::Angles(self.args(own))));
                }
                syn::PathArguments::Parenthesized(own) => {
                    let params = own.inputs.iter().map(|ty| self.ty(ty)).collect();
                    let output = self.output(&own.output);
                    let has_names = has_lifetime(own.to_token_stream());
                    let own = Args::Function {
                        params,
                        output,
                        has_names,
                    };
                    args.push((at as u32, own));
                }
            }
        }
        let place = self.place_of_path(qself, path);
        let has_lifetime = path
            .segments
            .iter()
            .any(|segment| match &segment.arguments {
                syn::PathArguments::AngleBracketed(own) => is_with_lifetime(own),
                _ => false,
            });
        let path = Path {
            start,
            has_lifetime,
            names: names.into(),
            args: (!args.is_empty()).then(|| args.into()),
        };
        self.keep_at(place, path)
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
                    Arg::Unread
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
        let place = self.at(ty.span());
        let ty = match ty {
            syn::Type::Paren(ty) => return self.ty(&ty.elem),
            syn::Type::Group(ty) => return self.ty(&ty.elem),
            syn::Type::Path(ty) => TypeRef::Path(self.path(ty.qself.as_ref(), &ty.path)),
            syn::Type::Reference(ty) => TypeRef::Ref {
                is_mut: ty.mutability.is_some(),
                of: self.ty(&ty.elem),
                lifetime: match &ty.lifetime {
                    Some(name) if name.ident != "_" => Some(self.word(&name.ident.to_string())),
                    _ => None,
                },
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
                kind: PointerKind {
                    is_unsafe: ty.unsafety.is_some(),
                    is_variadic: ty.variadic.is_some(),
                    abi: ty.abi.as_ref().map(|abi| match &abi.name {
                        Some(name) => self.word(&name.value()),
                        None => self.word("C"),
                    }),
                    has_names: has_lifetime(ty.to_token_stream()),
                },
            },
            syn::Type::TraitObject(ty) => TypeRef::Dyn(self.traits(&ty.bounds)),
            syn::Type::ImplTrait(ty) => TypeRef::Impl(self.traits(&ty.bounds)),
            syn::Type::Never(_) => TypeRef::Never,
            syn::Type::Infer(_) => TypeRef::Infer,
            syn::Type::Macro(ty) => TypeRef::Macro(self.call_of_macro(&ty.mac, Stands::Type)),
            other => {
                self.unread(other.span());
                TypeRef::Unread
            }
        };
        self.keep(place, ty)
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
        let own = self.block_of(&block.stmts, braces);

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
            syn::Expr::Macro(own) => return self.macro_call(&own.mac, Stands::Expr),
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
                return self.call(own, Expr::For, sign, whole);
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
                let whole = self.from(callee, own.paren_token.span.close());
                let sign = self.at(own.paren_token.span.open());
                return self.call(Call { callee, args }, Expr::Call, sign, whole);
            }
            syn::Expr::MethodCall(own) => {
                let of = self.expr(&own.receiver);
                let name = self.name(&own.method);
                let types = own.turbofish.as_ref().map(|args| self.args(args));
                let args = self.exprs(&own.args);
                let call = MethodCall {
                    of,
                    name,
                    edition: self.edition_at(own.method.span()),
                    types,
                    has_lifetime: own.turbofish.as_ref().is_some_and(is_with_lifetime),
                    args,
                };
                let whole = self.from(of, own.paren_token.span.close());
                let sign = self.at(own.method.span());
                return self.call(call, Expr::MethodCall, sign, whole);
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
                let operator = Operator {
                    kind: OperatorKind::Index,
                    of,
                    other: Some(index),
                };
                let whole = self.from(of, own.bracket_token.span.close());
                let sign = self.at(own.bracket_token.span.open());
                return self.operator(operator, sign, whole);
            }
            syn::Expr::Unary(own) => {
                let of = self.expr(&own.expr);
                let (kind, sign) = match own.op {
                    syn::UnOp::Deref(sign) => (Some(OperatorKind::Deref), sign.span),
                    syn::UnOp::Not(sign) => (Some(OperatorKind::Not), sign.span),
                    syn::UnOp::Neg(sign) => (Some(OperatorKind::Neg), sign.span),
                    _ => (None, own.op.span()),
                };
                let place = self.at(sign);
                let whole = self.to(place, of);
                if let Some(kind) = kind {
                    let other = None;
                    return self.operator(Operator { kind, of, other }, place, whole);
                }
                self.unread(sign);
                (Expr::Unread, place, whole)
            }
            syn::Expr::Binary(own) => {
                let (left, right) = (self.expr(&own.left), self.expr(&own.right));
                let (sign, whole) = (self.at(own.op.span()), self.between(left, right));
                let code = match (&own.op, binary(&own.op)) {
                    (syn::BinOp::And(_), _) => Expr::Lazy(LazyOp::And, left, right),
                    (syn::BinOp::Or(_), _) => Expr::Lazy(LazyOp::Or, left, right),
                    (_, Some(kind)) => {
                        let operator = Operator {
                            kind,
                            of: left,
                            other: Some(right),
                        };
                        return self.operator(operator, sign, whole);
                    }
                    (_, None) => {
                        self.unread(own.op.span());
                        Expr::Unread
                    }
                };
                (code, sign, whole)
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
                let operator = Operator {
                    kind: OperatorKind::Try,
                    of,
                    other: None,
                };
                let sign = own.question_token.span;
                return self.operator(operator, self.at(sign), self.from(of, sign));
            }
            syn::Expr::Await(own) => {
                let of = self.expr(&own.base);
                let operator = Operator {
                    kind: OperatorKind::Await,
                    of,
                    other: None,
                };
                let sign = own.await_token.span;
                return self.operator(operator, self.at(sign), self.from(of, sign));
            }
            syn::Expr::Return(own) => {
                let value = self.maybe(own.expr.as_ref());
                let sign = self.at(own.return_token.span);
                let whole = value.map_or(sign, |value| self.to(sign, value));
                (Expr::Return(value), sign, whole)
            }
            syn::Expr::Break(own) => {
                let label = own
                    .label
                    .as_ref()
                    .map(|label| self.local_name(&label.ident));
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
                let label = own
                    .label
                    .as_ref()
                    .map(|label| self.local_name(&label.ident));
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

                (Expr::Unread, place, place)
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

    fn call_of_macro(&mut self, call: &syn::Macro, stands: Stands) -> MacroCallId {
        self.note_call(call, stands);
        let path = self.path(None, &call.path);
        self.keep_at(
            self.place_of_macro(call),
            MacroCall {
                path,
                has_impl: can_have_impl(call.tokens.clone()),
                made: Expanded::Not(NotExpanded::NotReached),
            },
        )
    }

    fn macro_call(&mut self, call: &syn::Macro, stands: Stands) -> ExprId {
        let place = self.place_of_macro(call);
        let call = self.call_of_macro(call, stands);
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
            syn::Lit::ByteStr(own) => Literal::Bytes(own.value().len()),
            syn::Lit::CStr(_) => Literal::CText,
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
                Literal::Unread
            }
        };
        let place = self.at(literal.span());
        self.add(Expr::Literal(code), place, place)
    }

    fn suffix(&mut self, suffix: &str) -> Option<Name> {
        (!suffix.is_empty()).then(|| self.word(suffix))
    }

    /// `place` has the words before the name too.
    fn local(&mut self, place: BodyPlace, local: Local) -> LocalId {
        let from = match local.from {
            Origin::Value(id) | Origin::PartOf(id) => Some(id),
            Origin::Param | Origin::Later => None,
        };
        let id = self.ids.part_with(place, from);
        self.code.locals.push(id, local, ());
        id
    }

    fn pats<'p>(&mut self, all: impl IntoIterator<Item = &'p syn::Pat>) -> Box<[PatId]> {
        all.into_iter().map(|pat| self.pat(pat)).collect()
    }

    fn pat(&mut self, pat: &syn::Pat) -> PatId {
        let whole = self.whole_pat(pat);
        let (pat, place) = match pat {
            syn::Pat::Paren(own) => return self.pat(&own.pat),
            syn::Pat::Ident(own) => {
                let name = self.local_name(&own.ident);
                let (is_ref, is_mut) = (own.by_ref.is_some(), own.mutability.is_some());
                let inner = own.subpat.as_ref().map(|(_, inner)| self.pat(inner));
                let is_plain = !is_ref && !is_mut && inner.is_none();
                let words = [
                    own.by_ref.map(|word| word.span),
                    own.mutability.map(|word| word.span),
                ];
                let first = words.into_iter().flatten().next();
                let local = Local {
                    name,
                    is_ref,
                    is_mut,
                    from: self.from,
                };
                let place = self.place(first.unwrap_or(own.ident.span()), own.ident.span());
                let bind = Pat::Bind {
                    local: self.local(place, local),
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
                Pat::Macro(self.call_of_macro(&own.mac, Stands::Pat(self.from))),
                self.place_of_macro(&own.mac),
            ),
            other => {
                let place = self.unread(other.span());
                (Pat::Unread, place)
            }
        };
        self.add_pat(pat, place, whole)
    }

    fn add_pat(&mut self, pat: Pat, sign: BodyPlace, whole: BodyPlace) -> PatId {
        let id = self.ids.part(whole);
        self.code.pats.push(id, pat, sign);
        id
    }

    fn whole_pat(&self, pat: &syn::Pat) -> BodyPlace {
        match pat {
            // By far the most, and `span` writes out all tokens
            syn::Pat::Ident(own) if own.by_ref.is_none() && own.mutability.is_none() => {
                let last = own.subpat.as_ref().map(|(_, inner)| inner.span());
                self.place(own.ident.span(), last.unwrap_or(own.ident.span()))
            }
            pat => self.at(pat.span()),
        }
    }

    fn params(&mut self, inputs: &Inputs, has_types: bool) -> Box<[Param]> {
        let params = inputs.iter().filter_map(|input| match input {
            syn::FnArg::Receiver(own) => {
                let name = self.local_word("self", own.self_token.span);
                let place = self.at(own.self_token.span);
                let local = Local {
                    name,
                    is_ref: false,
                    is_mut: own.mutability.is_some() && own.reference.is_none(),
                    from: Origin::Param,
                };
                let bind = Pat::Bind {
                    local: self.local(place, local),
                    is_plain: false,
                    inner: None,
                };
                Some(Param {
                    pat: self.add_pat(bind, place, place),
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
        braces: proc_macro2::extra::DelimSpan,
    ) -> BlockId {
        let around = self.here;
        let first_call = self.open.calls.len();
        let first_step = self.inner.len();
        self.inner.push(InnerStep::Enter(0));
        let all: Vec<&syn::Stmt> = all.into_iter().collect();
        let Parts {
            items,
            imports,
            statements,
            made_names,
        } = self.statements(&all, true);
        self.here = around;
        let number = self.end_of_items(first_step);

        let block = Block {
            items: items.into(),
            imports: imports.into(),
            statements: statements.into(),
            made_names: made_names.into(),
            number,
        };
        let (start, end) = (self.at(braces.open()).start, self.at(braces.close()));
        let id = self.ids.part(BodyPlace { start, ..end });
        self.stand_in_block(first_call, self.code.blocks.len());
        self.code.blocks.push(id, block, end);
        id
    }

    /// Ends the block whose first step this is, if an item in it gets a node. Otherwise nobody has to visit it.
    fn end_of_items(&mut self, first: usize) -> Option<u32> {
        let steps = &mut self.inner;
        let has_node = steps[first..].iter().any(|step| match step {
            InnerStep::Item(item) => made::in_graph(item).is_some(),
            InnerStep::Enter(_) | InnerStep::Leave => false,
        });
        if !has_node {
            steps.truncate(first);
            return None;
        }
        steps.push(InnerStep::Leave);
        let ends = steps.iter().filter(|step| matches!(step, InnerStep::Leave));
        let number = ends.count() as u32;
        steps[first] = InnerStep::Enter(number);
        Some(number)
    }

    /// Gives the visitor an item, also one that is left out and that the build script could bring: it notes what that could be.
    /// As everywhere in a file, it gets what each `cfg_attr` stands for.
    fn hand_over(&mut self, item: syn::Item, is_there: bool) {
        let conditions = extract_cfg_strings(attributes_of_item(&item));
        let can_be = || self.active_cfg.is_by_script(&conditions);
        if self.has_nodes && (is_there || can_be()) {
            self.inner.push(InnerStep::Item(item.into()));
        }
    }

    /// A `use` or `macro_rules!`. One with a `cfg_attr` that cannot be read goes as it is written.
    fn hand_over_name(&mut self, item: &syn::Item, is_there: bool) {
        let item = with_active(item, self.active_cfg).unwrap_or_else(|_| item.clone());
        self.hand_over(item, is_there);
    }

    /// An item that gets a node.
    fn item_in_graph(
        &mut self,
        item: &syn::Item,
        (is_type, is_value): (bool, bool),
    ) -> Option<Item> {
        // With a condition that cannot be read, nobody knows what the item is.
        let Ok(item) = with_active(item, self.active_cfg) else {
            self.unread(item.span());
            return Some(Item::unread());
        };
        let (attributes, name) = match &item {
            syn::Item::Const(own) => (&own.attrs, Some(&own.ident)),
            syn::Item::Static(own) => (&own.attrs, Some(&own.ident)),
            syn::Item::Fn(own) => (&own.attrs, Some(&own.sig.ident)),
            syn::Item::Struct(own) => (&own.attrs, Some(&own.ident)),
            syn::Item::Enum(own) => (&own.attrs, Some(&own.ident)),
            syn::Item::Union(own) => (&own.attrs, Some(&own.ident)),
            syn::Item::Type(own) => (&own.attrs, Some(&own.ident)),
            syn::Item::Trait(own) => (&own.attrs, Some(&own.ident)),
            syn::Item::Impl(own) => (&own.attrs, None),
            _ => unreachable!("`in_graph` names the kinds"),
        };
        let is_there = self.is_active(attributes);
        let name = name.filter(|_| is_there).map(|name| self.name(name));
        self.hand_over(item, is_there);
        if !is_there {
            return None;
        }
        Some(Item {
            name,
            kind: ItemKind::InGraph { is_type, is_value },
            ..Item::unread()
        })
    }

    /// `has_end`: a `}` comes after them, and not the end of what a macro made.
    fn statements(&mut self, all: &[&syn::Stmt], has_end: bool) -> Parts {
        let mut statements = Vec::new();
        let (mut items, mut imports, mut made_names) = (Vec::new(), Vec::new(), Vec::new());
        // They hold in all of the block
        for statement in all {
            if let syn::Stmt::Item(syn::Item::Use(own)) = statement
                && self.is_active(&own.attrs)
            {
                let front = own.leading_colon.map(|_| self.front(own.leading_colon));
                self.imports(&own.tree, front, None, &mut Vec::new(), &mut imports);
            }
        }
        self.link_block(all);
        for (number, statement) in all.iter().enumerate() {
            let is_last = number + 1 == all.len();
            if let syn::Stmt::Item(item) = statement {
                self.note_makers(item, attributes_of_item(item));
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
                syn::Stmt::Item(item @ syn::Item::Use(own)) => {
                    let is_there = self.is_active(&own.attrs);
                    if is_there {
                        only_last_is_value(&mut statements, true);
                    }
                    self.hand_over_name(item, is_there);
                }
                syn::Stmt::Item(item @ syn::Item::Macro(own)) => {
                    let is_there = self.is_active(&own.attrs);
                    if own.ident.is_some() || !is_there {
                        self.hand_over_name(item, is_there);
                    }
                    if is_there {
                        self.words(own.mac.tokens.clone(), &mut made_names);
                        statements.push(match &own.ident {
                            None => Statement::Expr {
                                code: self.statement_call(&own.mac),
                                end: end_of(own.semi_token),
                            },
                            Some(macro_name) => {
                                let id = self.ids.apart(self.at(own.span()));
                                let name = self.name(macro_name);
                                self.code.macro_rules.push(id, MacroRules { name }, ());
                                self.link_rules(id, macro_name, &own.mac);
                                Statement::Macro(id)
                            }
                        });
                    }
                }
                syn::Stmt::Item(item) => {
                    if let Some(item) = self.item(item) {
                        items.push(item);
                        only_last_is_value(&mut statements, true);
                    }
                }
                // A `;` alone. It does nothing, and what comes before it is not the value of the block.
                syn::Stmt::Expr(syn::Expr::Verbatim(code), Some(_)) if code.is_empty() => {
                    only_last_is_value(&mut statements, true);
                }
                syn::Stmt::Expr(code, end) => {
                    if self.is_active(attributes_of(code)) {
                        statements.push(Statement::Expr {
                            code: self.expr(code),
                            end: end_of(*end),
                        });
                    }
                }
                syn::Stmt::Macro(own) => {
                    if self.is_active(&own.attrs) {
                        self.words(own.mac.tokens.clone(), &mut made_names);
                        let is_value = own.semi_token.is_none();
                        // As in rustc, `f!()` before the `}` is an expression, and `f! {}` is not
                        let is_brace = matches!(own.mac.delimiter, syn::MacroDelimiter::Brace(_));
                        let is_expr = is_value && is_last && has_end && !is_brace;
                        let code = match is_expr {
                            true => self.macro_call(&own.mac, Stands::Expr),
                            false => self.statement_call(&own.mac),
                        };
                        let end = end_of(own.semi_token);
                        statements.push(Statement::Expr { code, end });
                    }
                }
            }
        }
        only_last_is_value(&mut statements, false);
        let mut seen = HashSet::new();
        made_names.retain(|name| seen.insert(*name));
        Parts {
            items,
            imports,
            statements,
            made_names,
        }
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

    /// `front`: `None` if each part of a `{..}` says by itself what stands in front of its names.
    fn imports(
        &mut self,
        tree: &syn::UseTree,
        front: Option<Front>,
        first: Option<Span>,
        path: &mut Vec<Name>,
        found: &mut Vec<Import>,
    ) {
        let known = path.len();
        let first = first.or_else(|| match tree {
            syn::UseTree::Path(own) => Some(own.ident.span()),
            syn::UseTree::Name(own) => Some(own.ident.span()),
            syn::UseTree::Rename(own) => Some(own.ident.span()),
            syn::UseTree::Glob(own) => Some(own.star_token.span()),
            syn::UseTree::Group(_) => None,
        });
        let front = front.or_else(|| self.front_in_use(tree).map(|(front, _)| front));
        let brings = match tree {
            syn::UseTree::Path(own) => {
                path.push(self.name(&own.ident));
                self.imports(&own.tree, front, first, path, found);
                path.truncate(known);
                return;
            }
            syn::UseTree::Group(own) => {
                for tree in &own.items {
                    self.imports(tree, front, first, path, found);
                }
                return;
            }
            syn::UseTree::Name(own) => match path.last() {
                Some(last) if own.ident == "self" => Brings::OnlyType(*last),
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
                    false if own.ident == "self" => Brings::OnlyType(self.name(&own.rename)),
                    false => Brings::Name(self.name(&own.rename)),
                }
            }
            syn::UseTree::Glob(_) => Brings::All,
        };
        found.push(Import {
            // `use *;` has no first name.
            front: front.unwrap_or(Front::Nothing),
            edition: first.and_then(|first| self.edition_at(first)),
            path: path[..].into(),
            brings,
        });
        path.truncate(known);
    }

    fn generics(&mut self, generics: &syn::Generics) -> Generics {
        let (mut params, mut bounds) = (Vec::new(), Vec::new());
        let mut without_traits = Vec::new();
        for param in &generics.params {
            match param {
                syn::GenericParam::Type(own) => {
                    let name = self.name(&own.ident);
                    params.push(name);
                    for of_trait in self.traits(&own.bounds) {
                        let path = Path {
                            start: PathStart::Names(Front::Nothing),
                            names: [name].into(),
                            args: None,
                            has_lifetime: false,
                        };
                        let place = self.at(own.ident.span());
                        let path = self.keep_at(place, path);
                        bounds.push((self.keep(place, TypeRef::Path(path)), of_trait));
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
                    if traits.is_empty() {
                        without_traits.push(ty);
                    }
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
            without_traits: without_traits.into(),
        }
    }

    fn fields<'f>(&mut self, all: impl IntoIterator<Item = &'f syn::Field>) -> Box<[Field]> {
        let mut fields = Vec::new();
        for field in all {
            if self.is_active(&field.attrs) {
                let name = match &field.ident {
                    Some(name) => self.name(name),
                    None => self.word(&fields.len().to_string()),
                };
                let ty = self.ty(&field.ty);
                fields.push(Field { name, ty });
            }
        }
        fields.into()
    }

    fn derives(&mut self, attributes: &[syn::Attribute]) -> Box<[PathId]> {
        let mut derives = Vec::new();
        for attribute in attributes {
            if DerivePath::has_some(std::slice::from_ref(attribute)) {
                let parser =
                    syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated;
                match attribute.parse_args_with(parser) {
                    Ok(paths) => derives.extend(paths.iter().map(|path| self.path(None, path))),
                    Err(_) => {
                        self.unread(attribute.span());
                    }
                }
            }
        }
        derives.into()
    }

    fn inner_function(
        &mut self,
        signature: &syn::Signature,
        block: Option<&syn::Block>,
    ) -> ItemKind {
        ItemKind::Function(Function {
            is_async: signature.asyncness.is_some(),
            is_unsafe: signature.unsafety.is_some(),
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
            derives: self.derives(attributes),
            generics: generics.map_or_else(Generics::default, |own| self.generics(own)),
            kind: kind(self),
        })
    }

    /// Imports and macros are read in [`Self::block_of`].
    fn item(&mut self, item: &syn::Item) -> Option<Item> {
        if self.has_nodes
            && let Some(names) = made::in_graph(item)
        {
            return self.item_in_graph(item, names);
        }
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
                    ItemKind::Union(lowering.fields(&own.fields.named))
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
                derives: Box::default(),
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
            syn::Item::Mod(own) => self.named(&own.attrs, &own.ident, None, |lowering| {
                let Some((braces, items)) = &own.content else {
                    lowering.unread(own.span());
                    return ItemKind::Unread;
                };
                let items: Vec<_> = items.iter().cloned().map(syn::Stmt::Item).collect();
                let around = lowering.here;
                lowering.link(LinkKind::Module);
                let has_nodes = std::mem::take(&mut lowering.has_nodes);
                let block = lowering.block_of(&items, braces.span);
                lowering.has_nodes = has_nodes;
                lowering.here = around;
                ItemKind::Module(block)
            }),
            syn::Item::ForeignMod(own) => self.is_active(&own.attrs).then(|| {
                let names = own.items.iter().filter_map(|item| self.foreign_name(item));
                Item {
                    kind: ItemKind::Foreign(names.collect()),
                    ..Item::unread()
                }
            }),
            other => {
                self.unread(other.span());
                let name = match other {
                    syn::Item::Verbatim(tokens) => name_of_macro(tokens),
                    _ => None,
                };
                Some(Item {
                    name: name.map(|name| self.name(&name)),
                    ..Item::unread()
                })
            }
        }
    }

    fn variants<'v>(&mut self, all: impl Iterator<Item = &'v syn::Variant>) -> ItemKind {
        let variants = all.filter_map(|variant| {
            self.is_active(&variant.attrs).then(|| Variant {
                name: self.name(&variant.ident),
                fields: self.fields(&variant.fields),
                is_value: !matches!(variant.fields, syn::Fields::Named(_)),
                value: {
                    let value = variant.discriminant.as_ref();
                    value.map(|(_, value)| self.expr(value))
                },
            })
        });
        ItemKind::Enum(variants.collect())
    }

    /// `None` if a `cfg` leaves it out.
    fn foreign_name(&mut self, item: &syn::ForeignItem) -> Option<Option<Name>> {
        if let syn::ForeignItem::Fn(syn::ForeignItemFn { attrs, .. })
        | syn::ForeignItem::Static(syn::ForeignItemStatic { attrs, .. })
        | syn::ForeignItem::Type(syn::ForeignItemType { attrs, .. })
        | syn::ForeignItem::Macro(syn::ForeignItemMacro { attrs, .. }) = item
        {
            self.note_makers(item, attrs);
        }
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
        if let syn::TraitItem::Const(syn::TraitItemConst { attrs, .. })
        | syn::TraitItem::Fn(syn::TraitItemFn { attrs, .. })
        | syn::TraitItem::Type(syn::TraitItemType { attrs, .. })
        | syn::TraitItem::Macro(syn::TraitItemMacro { attrs, .. }) = item
        {
            self.note_makers(item, attrs);
        }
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
        if let syn::ImplItem::Const(syn::ImplItemConst { attrs, .. })
        | syn::ImplItem::Fn(syn::ImplItemFn { attrs, .. })
        | syn::ImplItem::Type(syn::ImplItemType { attrs, .. })
        | syn::ImplItem::Macro(syn::ImplItemMacro { attrs, .. }) = item
        {
            self.note_makers(item, attrs);
        }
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

/// What stands in a block. See [`Block`].
struct Parts {
    items: Vec<Item>,
    imports: Vec<Import>,
    statements: Vec<Statement>,
    made_names: Vec<Name>,
}

/// Finds the attributes, wherever they are.
#[derive(Default)]
struct Attributes {
    /// Each still without its place.
    all: Vec<(Option<Span>, Attribute)>,
    /// All that were visited.
    seen: HashSet<*const syn::Attribute>,
    /// Those that are no call of a macro in this code.
    no_macros: HashSet<*const syn::Attribute>,
    /// See [`Lowering::has_nodes`]. Those of an item with a node are in the graph.
    has_nodes: bool,
}

impl Attributes {
    fn new(has_nodes: bool) -> Self {
        Self {
            has_nodes,
            ..Self::default()
        }
    }

    /// The attributes of a part of an item or an expression. rustc calls no macro there: "expected non-macro attribute, found
    /// attribute macro".
    fn of_part(&mut self, attributes: &[syn::Attribute]) {
        let all = attributes.iter().map(std::ptr::from_ref);
        self.no_macros.extend(all);
    }
}

/// `name` in `macro name { .. }`, which only nightly Rust and the standard library have.
/// Whether one of the arguments is a lifetime.
fn is_with_lifetime(args: &syn::AngleBracketedGenericArguments) -> bool {
    let mut args = args.args.iter();
    args.any(|arg| matches!(arg, syn::GenericArgument::Lifetime(_)))
}

fn name_of_macro(tokens: &TokenStream) -> Option<Ident> {
    let mut words = tokens.clone().into_iter().filter_map(|token| match token {
        TokenTree::Ident(word) => Some(word),
        _ => None,
    });
    words
        .find(|word| word == "macro")
        .and_then(|_| words.next())
}

fn end_of(semicolon: Option<syn::Token![;]>) -> StatementEnd {
    match semicolon {
        Some(_) => StatementEnd::Semicolon,
        None => StatementEnd::Value,
    }
}

/// Of `statements`, only the last can be the value of the block. `has_more`: an item comes after them.
fn only_last_is_value(statements: &mut [Statement], has_more: bool) {
    let count = statements.len() - usize::from(!has_more && !statements.is_empty());
    for statement in &mut statements[..count] {
        if let Statement::Expr { end, .. } = statement
            && *end == StatementEnd::Value
        {
            *end = StatementEnd::Block;
        }
    }
}

/// One that a `cfg_attr` adds stands inside of it, without a `#[ ]` of its own.
fn span_of(attribute: &syn::Attribute) -> Option<Span> {
    let mut spans = [attribute.span(), attribute.meta.span()].into_iter();
    spans.find(|span| !span.byte_range().is_empty())
}

impl<'ast> Visit<'ast> for Attributes {
    fn visit_attribute(&mut self, attribute: &'ast syn::Attribute) {
        self.seen.insert(attribute);
        if !attribute.path().is_ident("doc") {
            let is_call = !self.no_macros.contains(&std::ptr::from_ref(attribute));
            let found = Attribute {
                place: BodyPlace { start: 0, end: 0 },
                path: AttributePath::names_of(attribute.path()).join("::").into(),
                is_open: can_change_code(attribute),
                can_make_impl: is_call && can_be_macro(&attribute.meta),
                can_make_trait: is_call && can_change_code(attribute),
            };
            self.all.push((span_of(attribute), found));
        }
    }

    fn visit_item(&mut self, item: &'ast syn::Item) {
        if self.has_nodes && made::in_graph(item).is_some() {
            return;
        }
        let has_nodes = self.has_nodes;
        self.has_nodes &= !matches!(item, syn::Item::Mod(_));
        visit::visit_item(self, item);
        self.has_nodes = has_nodes;
    }

    // Each kind that is not here counts as one whose attributes can be macros.

    fn visit_field(&mut self, own: &'ast syn::Field) {
        self.of_part(&own.attrs);
        syn::visit::visit_field(self, own);
    }

    fn visit_variant(&mut self, own: &'ast syn::Variant) {
        self.of_part(&own.attrs);
        syn::visit::visit_variant(self, own);
    }

    fn visit_type_param(&mut self, own: &'ast syn::TypeParam) {
        self.of_part(&own.attrs);
        syn::visit::visit_type_param(self, own);
    }

    fn visit_const_param(&mut self, own: &'ast syn::ConstParam) {
        self.of_part(&own.attrs);
        syn::visit::visit_const_param(self, own);
    }

    fn visit_lifetime_param(&mut self, own: &'ast syn::LifetimeParam) {
        self.of_part(&own.attrs);
        syn::visit::visit_lifetime_param(self, own);
    }

    fn visit_fn_arg(&mut self, own: &'ast syn::FnArg) {
        self.of_part(match own {
            syn::FnArg::Receiver(own) => &own.attrs,
            syn::FnArg::Typed(own) => &own.attrs,
        });
        syn::visit::visit_fn_arg(self, own);
    }

    fn visit_arm(&mut self, own: &'ast syn::Arm) {
        self.of_part(&own.attrs);
        syn::visit::visit_arm(self, own);
    }

    fn visit_field_value(&mut self, own: &'ast syn::FieldValue) {
        self.of_part(&own.attrs);
        syn::visit::visit_field_value(self, own);
    }

    fn visit_field_pat(&mut self, own: &'ast syn::FieldPat) {
        self.of_part(&own.attrs);
        syn::visit::visit_field_pat(self, own);
    }
}

fn attributes_of_item(item: &syn::Item) -> &[syn::Attribute] {
    macro_rules! attributes {
        ($($kind:ident)+) => {
            match item {
                $(syn::Item::$kind(item) => &item.attrs,)+
                // Its attributes stay calls that nobody knows
                _ => &[],
            }
        };
    }
    attributes!(
        Const Enum ExternCrate Fn ForeignMod Impl Macro Mod Static Struct Trait TraitAlias Type Union Use
    )
}

impl Item {
    fn unread() -> Self {
        Self {
            name: None,
            derives: Box::default(),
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

fn has_lifetime(tokens: TokenStream) -> bool {
    tokens.into_iter().any(|token| match token {
        TokenTree::Punct(mark) => mark.as_char() == '\'',
        TokenTree::Group(group) => has_lifetime(group.stream()),
        TokenTree::Ident(_) | TokenTree::Literal(_) => false,
    })
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::TestIds as _;
    use crate::parser::nodes::FunctionNodeId;

    fn lowered(text: &str) -> Code {
        let cfg = ActiveCfg::of_package(&Default::default(), &Default::default()).expect("a cfg");
        let code: syn::ItemFn = syn::parse_str(text).expect("a function");
        let owner = FunctionNodeId::new_test(ploke_core::NodeId::Synthetic(Uuid::nil()));
        let (inputs, block) = (&code.sig.inputs, &code.block);
        Lowering::function(owner.into(), 0, (&cfg, false), inputs, block, None, false).0
    }

    #[test]
    fn a_macro_in_the_code_is_a_statement_at_its_place() {
        let code = lowered(
            "fn f() { let a = 1; macro_rules! m { () => { a } } m!(); macro_rules! m { () => {} } }",
        );
        let Root::Code(root) = code.root else {
            panic!("a body");
        };
        let Expr::Block(_, block) = code[root] else {
            panic!("a block");
        };
        let kinds = code[block].statements.iter().map(|one| match one {
            Statement::Let { .. } => "let",
            Statement::Expr { .. } => "code",
            Statement::Macro(id) => code.text(code[*id].name),
        });
        assert_eq!(kinds.collect::<Vec<_>>(), ["let", "m", "code", "m"]);
        assert_eq!(code.macro_rules.len(), 2);
    }

    #[test]
    fn no_written_name_is_hidden() {
        let code = lowered("fn f(a: u8) { let b = a; 'c: loop { break 'c; } }");
        assert!(
            code.names
                .iter()
                .all(|(name, _)| code.hidden(name).is_none())
        );
    }
}
