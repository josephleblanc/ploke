//! Reads the code of functions, consts and statics: see [`crate::parser::bodies`].
//!
//! The order in which names become known is that of `rustc_resolve::late`: items and imports of a block hold in all of
//! it, a `let` from the next statement on, and nothing local goes into a function, const or impl inside the code.

use std::ops::Range;

use proc_macro2::Span;
use quote::ToTokens;
use syn::spanned::Spanned as _;
use syn::visit::{self, Visit};

use super::attribute_processing::should_include_item;
use super::cfg_evaluator::ActiveCfg;
use super::state::VisitorState;
use crate::parser::bodies::{
    Body, BodyImport, BodyOwnerId, BodyPlace, BodyScope, BodyUse, ItemNames, LocalName, PathStart,
    UseKind, Wanted,
};
use crate::parser::code::Code;
use crate::parser::code::lower::Lowering;

use crate::parser::nodes::ItemSpan;

type Inputs = syn::punctuated::Punctuated<syn::FnArg, syn::Token![,]>;

impl VisitorState {
    /// The code of a function. `item` is where the function stands.
    pub(super) fn read_body(
        &mut self,
        owner: impl Into<BodyOwnerId>,
        item: ItemSpan,
        inputs: &Inputs,
        block: &syn::Block,
    ) {
        if self.keeps_bodies() {
            let owner = owner.into();
            let start = self.start_in_text(item);
            let mut reader = Reader::new(owner, start, &self.active_cfg);
            reader.function(inputs, block);
            self.code_graph.bodies.push(reader.body.into());
            let code = Lowering::function(owner, start, &self.active_cfg, inputs, block);
            self.code_graph.codes.push(code.into());
        }
    }

    /// The value of a const or static.
    pub(super) fn read_value(
        &mut self,
        owner: impl Into<BodyOwnerId>,
        item: ItemSpan,
        value: &syn::Expr,
    ) {
        if self.keeps_bodies() {
            let owner = owner.into();
            let start = self.start_in_text(item);
            let mut reader = Reader::new(owner, start, &self.active_cfg);
            reader.value(value);
            self.code_graph.bodies.push(reader.body.into());
            let code = Lowering::value(owner, start, &self.active_cfg, value);
            self.code_graph.codes.push(code.into());
        }
    }

    /// The same for edition 2015, whose code is read by `syn` 1.
    pub(super) fn read_body_syn1(
        &mut self,
        owner: impl Into<BodyOwnerId>,
        item: ItemSpan,
        signature: &syn1::Signature,
        block: &syn1::Block,
    ) {
        if self.keeps_bodies() {
            let inputs = &signature.inputs;
            let code = quote::quote!(fn code(#inputs) #block);
            match syn::parse2::<syn::ItemFn>(self.new_words.restore(code)) {
                Ok(code) => self.read_body(owner, item, &code.sig.inputs, &code.block),
                Err(_) => self.unread_body(owner.into()),
            }
        }
    }

    pub(super) fn read_value_syn1(
        &mut self,
        owner: impl Into<BodyOwnerId>,
        item: ItemSpan,
        value: &syn1::Expr,
    ) {
        if self.keeps_bodies() {
            match syn::parse2(self.new_words.restore(value.to_token_stream())) {
                Ok(value) => self.read_value(owner, item, &value),
                Err(_) => self.unread_body(owner.into()),
            }
        }
    }

    /// Where an item starts in the text that was parsed: a file, a piece of it, or what a macro made.
    fn start_in_text(&self, item: ItemSpan) -> usize {
        let start = match item {
            ItemSpan::Written { place, .. } => place.range().start,
            ItemSpan::Made { start, .. } => start as usize,
        };
        let start = start.checked_sub(self.text_start);
        start.expect("an item is in the text that is read")
    }

    fn unread_body(&mut self, owner: BodyOwnerId) {
        self.code_graph.bodies.push(Body::unread(owner).into());
        self.code_graph.codes.push(Code::unread(owner).into());
    }

    /// Nothing uses the code of a built-in derive.
    fn keeps_bodies(&self) -> bool {
        cfg!(feature = "body_uses") && !self.source.is_derived()
    }
}

/// A name that a pattern made, or the end of what a function in the code can see.
enum Local {
    Name { name: String, of: LocalName },
    Wall,
}

/// How far back a name is looked for, so that long code does not take the square of its length.
const NEAR: usize = 64;

struct Reader<'a> {
    body: Body,
    /// Where the item starts.
    start: usize,
    active_cfg: &'a ActiveCfg,
    scope: usize,
    locals: Vec<Local>,
}

impl<'a> Reader<'a> {
    fn new(owner: BodyOwnerId, start: usize, active_cfg: &'a ActiveCfg) -> Self {
        Self {
            body: Body::new(owner),
            start,
            active_cfg,
            scope: 0,
            locals: Vec::new(),
        }
    }

    fn is_active(&self, attributes: &[syn::Attribute]) -> bool {
        attributes.is_empty() || should_include_item(attributes, self.active_cfg)
    }

    /// From the start of one token to the end of another. `Spanned::span` would write out all tokens between them first,
    /// such as the arguments of a macro call.
    fn place(&self, first: Span, last: Span) -> BodyPlace {
        let both = first.join(last).expect("a name is in one text");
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
        let first = qself.map_or_else(|| start_of_path(path), |qself| qself.lt_token.span);
        self.place(first, end_of_path(path))
    }

    fn function(&mut self, inputs: &Inputs, block: &syn::Block) {
        let known = self.locals.len();
        for input in inputs {
            if let syn::FnArg::Typed(input) = input
                && self.is_active(&input.attrs)
            {
                self.visit_pat(&input.pat);
            }
        }
        self.visit_block(block);
        self.locals.truncate(known);
    }

    fn value(&mut self, value: &syn::Expr) {
        // The items of this block are in the graph, with code of their own.
        if let syn::Expr::Block(value) = value {
            self.body.has_block = true;
            for statement in &value.block.stmts {
                if !matches!(statement, syn::Stmt::Item(_)) {
                    self.visit_stmt(statement);
                }
            }
            return;
        }
        self.visit_expr(value);
    }

    /// Reads something in a new scope inside the current one.
    fn within(&mut self, scope: BodyScope, read: impl FnOnce(&mut Self)) {
        let around = self.scope;
        self.scope = self.body.scopes.len();
        self.body.scopes.push(BodyScope {
            around: Some(around),
            ..scope
        });
        read(self);
        self.scope = around;
    }

    /// Reads an item in the code, which sees no local name around it.
    fn behind_wall(&mut self, scope: BodyScope, read: impl FnOnce(&mut Self)) {
        let known = self.locals.len();
        self.locals.push(Local::Wall);
        self.within(scope, read);
        self.locals.truncate(known);
    }

    /// The local name that `name` means, unless a scope further in has an item of this name.
    fn local(&self, name: &syn::Ident) -> Option<LocalName> {
        for local in self.locals.iter().rev() {
            match local {
                Local::Name { name: known, of } if name == known => return Some(*of),
                Local::Name { .. } => {}
                Local::Wall => return None,
            }
        }
        None
    }

    /// Whether a scope between here and that of `local` may give the name to something else.
    fn may_be_hidden(&self, name: &syn::Ident, local: LocalName) -> bool {
        let mut scope = self.scope;
        while scope != local.scope {
            let own = &self.body.scopes[scope];
            let is_imported =
                |import: &BodyImport| import.name.as_deref().is_none_or(|own| name == own);
            if own.imports.iter().any(is_imported) || own.items.iter().any(|(own, _)| name == own) {
                return true;
            }
            let Some(around) = own.around else {
                return false;
            };
            scope = around;
        }
        false
    }

    /// The local name that `name` may mean. `Err` if it surely means that, so that no item can be meant.
    fn local_or_item(&self, name: &syn::Ident) -> Result<Option<LocalName>, ()> {
        match self.local(name) {
            Some(local) if local.pattern.is_none() && !self.may_be_hidden(name, local) => Err(()),
            local => Ok(local),
        }
    }

    /// Adds names to those of the body, or finds a single one that is there already.
    /// With an empty one in front if the path starts with `::`.
    fn names<'n>(
        &mut self,
        has_colons: bool,
        names: impl IntoIterator<Item = &'n syn::Ident>,
    ) -> Range<u32> {
        let known = &mut self.body.names;
        let start = known.len();
        known.extend(has_colons.then(String::new));
        known.extend(names.into_iter().map(syn::Ident::to_string));
        if let [before @ .., one] = &known[..]
            && before.len() == start
        {
            let near = start.saturating_sub(NEAR);
            if let Some(same) = before[near..].iter().position(|name| name == one) {
                known.pop();
                let same = (near + same) as u32;
                return same..same + 1;
            }
        }
        start as u32..known.len() as u32
    }

    /// `f::<{ N + 1 }>()`: constants in arguments are left out, as types are.
    fn names_of(
        &mut self,
        qself: Option<&syn::QSelf>,
        path: &syn::Path,
    ) -> (PathStart, Range<u32>) {
        let (start, of) = match qself {
            None => (PathStart::Names, None),
            Some(qself) if qself.position > 0 => (PathStart::OfTrait, None),
            Some(qself) => match plain_type(&qself.ty) {
                Some(of) => (PathStart::Names, Some(of)),
                None => (PathStart::OfType, None),
            },
        };
        let has_colons = of.unwrap_or(path).leading_colon.is_some();
        let segments = of.into_iter().chain([path]).flat_map(|path| &path.segments);
        let names = segments.map(|segment| &segment.ident);
        (start, self.names(has_colons, names))
    }

    fn push(
        &mut self,
        place: BodyPlace,
        kind: UseKind,
        start: PathStart,
        names: Range<u32>,
        local: Option<LocalName>,
    ) {
        self.body.uses.push(BodyUse {
            place,
            kind,
            start,
            names,
            wanted: Wanted::Value,
            scope: self.scope,
            local,
        });
    }

    /// The path in `Lamp { .. }`, which names a type, so no local name can be meant.
    fn braces(&mut self, qself: &Option<syn::QSelf>, path: &syn::Path, kind: UseKind) {
        let place = self.place_of_path(qself.as_ref(), path);
        let (start, names) = self.names_of(qself.as_ref(), path);
        self.push(place, kind, start, names, None);
        if let Some(last) = self.body.uses.last_mut() {
            last.wanted = Wanted::Type;
        }
    }

    fn path(&mut self, qself: Option<&syn::QSelf>, path: &syn::Path, kind: UseKind) {
        let is_self = path.is_ident("self");
        if is_self && kind != UseKind::Call {
            return;
        }
        let single = match (qself, &path.leading_colon, path.segments.len()) {
            (None, None, 1) => Some(&path.segments[0].ident),
            _ => None,
        };
        let local = match single {
            Some(_) if is_self => Err(()),
            Some(name) => self.local_or_item(name),
            None => Ok(None),
        };
        if local.is_err() && kind != UseKind::Call {
            return;
        }
        let place = self.place_of_path(qself, path);
        let (start, names) = self.names_of(qself, path);
        match local {
            Ok(local) => self.push(place, kind, start, names, local),
            Err(()) => self.push(place, kind, PathStart::OfValue, names, None),
        }
    }

    /// `(self.run)()`, and `make()()`, whose place is the second `(`.
    fn call_of_value(&mut self, callee: &syn::Expr, open: Span) {
        let (span, name) = match callee {
            syn::Expr::Field(syn::ExprField {
                member: syn::Member::Named(name),
                ..
            }) => (name.span(), Some(name)),
            _ => (open, None),
        };
        let place = self.place(span, span);
        let names = self.names(false, name);
        self.push(place, UseKind::Call, PathStart::OfValue, names, None);
    }

    fn macro_call(&mut self, call: &syn::Macro) {
        let place = self.place(start_of_path(&call.path), call.delimiter.span().close());
        let (start, names) = self.names_of(None, &call.path);
        self.push(place, UseKind::MacroCall, start, names, None);
    }

    /// The name that a pattern makes.
    fn bind(&mut self, name: String, pattern: Option<usize>) {
        let of = LocalName {
            scope: self.scope,
            pattern,
        };
        self.locals.push(Local::Name { name, of });
    }

    fn scope_of(&self, statements: &[syn::Stmt]) -> Option<BodyScope> {
        let mut scope = BodyScope::default();
        for statement in statements {
            let syn::Stmt::Item(item) = statement else {
                continue;
            };
            use syn::Item::*;
            let (types, values, all) = ((true, false), (false, true), (true, true));
            let (attributes, name, (types, values)) = match item {
                Use(item) => {
                    if self.is_active(&item.attrs) {
                        let start = item.leading_colon.map(|_| String::new());
                        imports(&item.tree, start.into_iter().collect(), &mut scope.imports);
                    }
                    continue;
                }
                ExternCrate(item) => {
                    let name = item.rename.as_ref().map_or(&item.ident, |(_, name)| name);
                    scope.imports.push(BodyImport {
                        path: vec![String::new(), item.ident.to_string()],
                        name: Some(name.to_string()),
                    });
                    continue;
                }
                Const(item) => (&item.attrs, &item.ident, values),
                Static(item) => (&item.attrs, &item.ident, values),
                Fn(item) => (&item.attrs, &item.sig.ident, values),
                Struct(item) => match item.fields {
                    syn::Fields::Named(_) => (&item.attrs, &item.ident, types),
                    _ => (&item.attrs, &item.ident, all),
                },
                Enum(item) => (&item.attrs, &item.ident, types),
                Union(item) => (&item.attrs, &item.ident, types),
                Type(item) => (&item.attrs, &item.ident, types),
                Trait(item) => (&item.attrs, &item.ident, types),
                Mod(item) => (&item.attrs, &item.ident, types),
                _ => continue,
            };
            if self.is_active(attributes) {
                let names = ItemNames { types, values };
                scope.items.push((name.to_string(), names));
            }
        }
        (scope != BodyScope::default()).then_some(scope)
    }

    fn statements(&mut self, statements: &[syn::Stmt]) {
        for statement in statements {
            self.visit_stmt(statement);
        }
    }

    fn method(
        &mut self,
        attributes: &[syn::Attribute],
        signature: &syn::Signature,
        block: Option<&syn::Block>,
    ) {
        if let Some(block) = block
            && self.is_active(attributes)
        {
            self.behind_wall(generics_of(&signature.generics), |reader| {
                reader.function(&signature.inputs, block)
            });
        }
    }

    fn constant(&mut self, attributes: &[syn::Attribute], value: Option<&syn::Expr>) {
        if let Some(value) = value
            && self.is_active(attributes)
        {
            self.behind_wall(BodyScope::default(), |reader| reader.visit_expr(value));
        }
    }
}

impl<'ast> Visit<'ast> for Reader<'_> {
    fn visit_attribute(&mut self, _: &'ast syn::Attribute) {}
    fn visit_type(&mut self, _: &'ast syn::Type) {}
    fn visit_path_arguments(&mut self, _: &'ast syn::PathArguments) {}
    fn visit_angle_bracketed_generic_arguments(
        &mut self,
        _: &'ast syn::AngleBracketedGenericArguments,
    ) {
    }

    fn visit_block(&mut self, block: &'ast syn::Block) {
        let known = self.locals.len();
        match self.scope_of(&block.stmts) {
            Some(scope) => self.within(scope, |reader| reader.statements(&block.stmts)),
            None => self.statements(&block.stmts),
        }
        self.locals.truncate(known);
    }

    fn visit_stmt(&mut self, statement: &'ast syn::Stmt) {
        match statement {
            syn::Stmt::Local(local) => {
                if self.is_active(&local.attrs) {
                    if let Some(init) = &local.init {
                        self.visit_expr(&init.expr);
                        if let Some((_, other)) = &init.diverge {
                            self.visit_expr(other);
                        }
                    }
                    self.visit_pat(&local.pat);
                }
            }
            syn::Stmt::Item(item) => self.visit_item(item),
            syn::Stmt::Expr(code, _) => self.visit_expr(code),
            syn::Stmt::Macro(call) => {
                if self.is_active(&call.attrs) {
                    self.macro_call(&call.mac);
                }
            }
        }
    }

    fn visit_item(&mut self, item: &'ast syn::Item) {
        match item {
            syn::Item::Fn(item) => self.method(&item.attrs, &item.sig, Some(&item.block)),
            syn::Item::Const(item) => self.constant(&item.attrs, Some(&item.expr)),
            syn::Item::Static(item) => self.constant(&item.attrs, Some(&item.expr)),
            syn::Item::Impl(item) if self.is_active(&item.attrs) => {
                let scope = BodyScope {
                    has_self: true,
                    ..generics_of(&item.generics)
                };
                self.within(scope, |reader| {
                    for item in &item.items {
                        match item {
                            syn::ImplItem::Fn(item) => {
                                reader.method(&item.attrs, &item.sig, Some(&item.block))
                            }
                            syn::ImplItem::Const(item) => {
                                reader.constant(&item.attrs, Some(&item.expr))
                            }
                            _ => {}
                        }
                    }
                });
            }
            syn::Item::Trait(item) if self.is_active(&item.attrs) => {
                let scope = BodyScope {
                    has_self: true,
                    ..generics_of(&item.generics)
                };
                self.within(scope, |reader| {
                    for item in &item.items {
                        match item {
                            syn::TraitItem::Fn(item) => {
                                reader.method(&item.attrs, &item.sig, item.default.as_ref())
                            }
                            syn::TraitItem::Const(item) => {
                                let value = item.default.as_ref().map(|(_, value)| value);
                                reader.constant(&item.attrs, value)
                            }
                            _ => {}
                        }
                    }
                });
            }
            // A module in code sees nothing of what is around it, and nobody writes one with code in it.
            _ => {}
        }
    }

    fn visit_expr(&mut self, code: &'ast syn::Expr) {
        if !self.is_active(attributes_of(code)) {
            return;
        }
        let known = self.locals.len();
        match code {
            syn::Expr::Path(code) => self.path(code.qself.as_ref(), &code.path, UseKind::Value),
            syn::Expr::Call(call) => {
                let mut callee = &*call.func;
                while let syn::Expr::Paren(inner) = callee {
                    callee = &inner.expr;
                }
                match callee {
                    syn::Expr::Path(code) => {
                        self.path(code.qself.as_ref(), &code.path, UseKind::Call)
                    }
                    other => {
                        self.visit_expr(other);
                        self.call_of_value(other, call.paren_token.span.open());
                    }
                }
                call.args.iter().for_each(|code| self.visit_expr(code));
            }
            syn::Expr::MethodCall(call) => {
                self.visit_expr(&call.receiver);
                let place = self.place(call.method.span(), call.method.span());
                let name = self.names(false, [&call.method]);
                self.push(place, UseKind::MethodCall, PathStart::OfType, name, None);
                call.args.iter().for_each(|code| self.visit_expr(code));
            }
            syn::Expr::Struct(code) => {
                self.braces(&code.qself, &code.path, UseKind::Literal);
                for field in &code.fields {
                    if self.is_active(&field.attrs) {
                        self.visit_expr(&field.expr);
                    }
                }
                code.rest.iter().for_each(|code| self.visit_expr(code));
            }
            syn::Expr::Macro(code) => self.macro_call(&code.mac),
            // The names of a condition hold in the rest of it and in the block, but not after `else`.
            syn::Expr::If(code) => {
                self.visit_expr(&code.cond);
                self.visit_block(&code.then_branch);
                self.locals.truncate(known);
                if let Some((_, other)) = &code.else_branch {
                    self.visit_expr(other);
                }
            }
            syn::Expr::While(code) => {
                self.visit_expr(&code.cond);
                self.visit_block(&code.body);
                self.locals.truncate(known);
            }
            syn::Expr::Let(code) => {
                self.visit_expr(&code.expr);
                self.visit_pat(&code.pat);
            }
            syn::Expr::ForLoop(code) => {
                self.visit_expr(&code.expr);
                self.visit_pat(&code.pat);
                self.visit_block(&code.body);
                self.locals.truncate(known);
            }
            syn::Expr::Closure(code) => {
                code.inputs.iter().for_each(|input| self.visit_pat(input));
                self.visit_expr(&code.body);
                self.locals.truncate(known);
            }
            _ => visit::visit_expr(self, code),
        }
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        if !self.is_active(&arm.attrs) {
            return;
        }
        let known = self.locals.len();
        self.visit_pat(&arm.pat);
        if let Some((_, guard)) = &arm.guard {
            self.visit_expr(guard);
        }
        self.visit_expr(&arm.body);
        self.locals.truncate(known);
    }

    fn visit_pat(&mut self, pattern: &'ast syn::Pat) {
        match pattern {
            syn::Pat::Ident(own) => {
                let name = own.ident.to_string();
                let is_plain =
                    own.by_ref.is_none() && own.mutability.is_none() && own.subpat.is_none();
                // `Off` can be a constant, which the pattern then compares with. So can `off`, but only against the
                // naming rules of Rust, and then the graph has no link for it.
                if is_plain && name.starts_with(char::is_uppercase) {
                    let pattern = self.local_or_item(&own.ident).ok().map(|local| {
                        let place = self.place(own.ident.span(), own.ident.span());
                        let names = self.names(false, [&own.ident]);
                        self.push(place, UseKind::Pattern, PathStart::Names, names, local);
                        let number = self.body.uses.len() - 1;
                        self.body.uses[number].wanted = Wanted::Constant;
                        number
                    });
                    self.bind(name, pattern);
                    return;
                }
                if let Some((_, inner)) = &own.subpat {
                    self.visit_pat(inner);
                }
                self.bind(name, None);
            }
            syn::Pat::Path(own) => self.path(own.qself.as_ref(), &own.path, UseKind::Pattern),
            syn::Pat::TupleStruct(own) => {
                self.path(own.qself.as_ref(), &own.path, UseKind::Pattern);
                own.elems.iter().for_each(|inner| self.visit_pat(inner));
            }
            syn::Pat::Struct(own) => {
                self.braces(&own.qself, &own.path, UseKind::Pattern);
                for field in &own.fields {
                    if self.is_active(&field.attrs) {
                        self.visit_pat(&field.pat);
                    }
                }
            }
            syn::Pat::Range(own) => {
                for end in own.start.iter().chain(&own.end) {
                    match &**end {
                        syn::Expr::Path(end) => {
                            self.path(end.qself.as_ref(), &end.path, UseKind::Pattern)
                        }
                        end => self.visit_expr(end),
                    }
                }
            }
            syn::Pat::Macro(own) => self.macro_call(&own.mac),
            _ => visit::visit_pat(self, pattern),
        }
    }
}

fn start_of_path(path: &syn::Path) -> Span {
    match (&path.leading_colon, path.segments.first()) {
        (Some(colons), _) => colons.spans[0],
        (None, first) => first.map_or_else(Span::call_site, |first| first.ident.span()),
    }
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

/// The path of `Lamp` in `<Lamp>::new`.
fn plain_type(ty: &syn::Type) -> Option<&syn::Path> {
    match ty {
        syn::Type::Path(ty) if ty.qself.is_none() => Some(&ty.path),
        syn::Type::Group(ty) => plain_type(&ty.elem),
        syn::Type::Paren(ty) => plain_type(&ty.elem),
        _ => None,
    }
}

fn generics_of(generics: &syn::Generics) -> BodyScope {
    let params = generics.params.iter().filter_map(|param| match param {
        syn::GenericParam::Type(param) => Some(param.ident.to_string()),
        syn::GenericParam::Const(param) => Some(param.ident.to_string()),
        syn::GenericParam::Lifetime(_) => None,
    });
    BodyScope {
        params: params.collect(),
        ..BodyScope::default()
    }
}

fn imports(tree: &syn::UseTree, mut path: Vec<String>, found: &mut Vec<BodyImport>) {
    let mut add = |name: Option<&syn::Ident>, as_name: Option<String>| {
        if let Some(name) = name
            && name != "self"
        {
            path.push(name.to_string());
        }
        let name = as_name.map(|name| match (&name[..], path.last()) {
            ("_", _) => String::new(),
            ("self", Some(last)) => last.clone(),
            _ => name,
        });
        found.push(BodyImport {
            path: std::mem::take(&mut path),
            name,
        });
    };
    match tree {
        syn::UseTree::Path(tree) => {
            path.push(tree.ident.to_string());
            imports(&tree.tree, path, found);
        }
        syn::UseTree::Name(tree) => add(Some(&tree.ident), Some(tree.ident.to_string())),
        syn::UseTree::Rename(tree) => add(Some(&tree.ident), Some(tree.rename.to_string())),
        syn::UseTree::Glob(_) => add(None, None),
        syn::UseTree::Group(tree) => {
            for tree in &tree.items {
                imports(tree, path.clone(), found);
            }
        }
    }
}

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
