//! One walk over the code of an owner, with the scopes that hold at each place.
//!
//! Each `match` names every kind of part, so that a new one cannot be forgotten.

use super::names::{Leads, Meaning, Names, Rib, Scope, Site, UNREAD};
use super::types::{self, CodeStart, CodeTypes, Meant};
use super::*;
use crate::parser::code::{
    Arg, Args, Block, BlockId, Code, Expanded, Expr, ExprId, Function, Item, ItemKind, LocalId,
    MacroCallId, MethodCallId, OperatorKind, OrderOp, Param, Pat, PatId, PathId, PathStart, Root,
    Statement, TypeRef, TypeRefId,
};
use crate::resolve::impls::CodeSite;

use std::rc::Rc;

use ploke_mbe::BuiltinDerive;

type Done = Result<(), SynParserError>;

pub(super) struct Walk<'w, 'r, 'a, 'g> {
    scope: Scope<'w, 'r, 'a, 'g>,
    code: &'g Code,
    found: Named<'g>,
    headers: Vec<Header<'g>>,
    meant: Meant<'a>,
    /// The number of the use of each `x.name()`, whose lead comes with the types.
    methods: HashMap<MethodCallId, usize>,
    of_traits: Vec<OfTrait<'a>>,
}

/// A function of a trait that is used as a value. Which impl has it, the types say.
struct OfTrait<'a> {
    /// The number of its use.
    at: usize,
    id: ExprId,
    path: PathId,
    site: Rc<CodeSite<'a>>,
}

/// See [`BodyReport`].
#[derive(Default)]
pub(super) struct Named<'g> {
    pub(super) uses: Vec<CodeUse<'g>>,
    pub(super) locals: Vec<(PathId, LocalId)>,
    pub(super) types: CodeTypes,
}

/// The uses in the order of the text.
pub(super) fn uses_in<'g, 'a>(
    names: &Names<'_, 'a>,
    site: Site<'_>,
    code: &'g Code,
) -> Result<Named<'g>, SynParserError> {
    let mut walk = walk_of(names, site, code)?;
    walk.meant.locals = walk.found.locals.iter().copied().collect();
    let typed = types::types_in(names.impls, code, &walk.meant)?;
    let mut found = walk.found;
    for (id, meant) in typed.methods {
        let own = &mut found.uses[walk.methods[&id]];
        let name = code.text(code[id].name);
        let Leads { found, gaps, .. } = walk.scope.leads_of(meant, name, typed.types.gaps());
        own.leads = Answer::new(found, gaps);
    }
    for OfTrait { at, id, path, site } in &walk.of_traits {
        if let Some(Ok(types::Named::Item(own))) = walk.meant.values.get(path)
            && let Some(name) = code[*path].names.last()
            && let args = typed.types.args(code, *id)
            && let Some(lead) =
                (walk.scope).lead_of_impl(site, &own.scheme, args, code.text(*name))?
        {
            found.uses[*at].leads = Answer::All(vec![lead]);
        }
    }
    for one in &mut found.uses {
        let leads = match &mut one.leads {
            Answer::All(leads) => leads,
            Answer::AtLeast(some) => &mut some.found,
        };
        for lead in leads {
            if let LeadTo::Item(id) = lead.to
                && names.elsewhere.has(id)
            {
                lead.to = LeadTo::Elsewhere(id);
            }
        }
    }
    found.types = typed.types;
    found.uses.sort_by_key(|one| (one.place, one.kind));
    found.locals.sort_unstable();
    Ok(found)
}

/// The headers of the impls. No type of an expression is asked for: that needs the impls.
pub(super) fn headers_in<'g>(
    names: &Names<'_, '_>,
    site: Site<'_>,
    code: &'g Code,
) -> Result<Vec<Header<'g>>, SynParserError> {
    walk_of(names, site, code).map(|walk| walk.headers)
}

fn walk_of<'w, 'r, 'a, 'g>(
    names: &'w Names<'r, 'a>,
    site: Site<'r>,
    code: &'g Code,
) -> Result<Walk<'w, 'r, 'a, 'g>, SynParserError> {
    let mut walk = Walk {
        scope: Scope::new(names, site, code),
        code,
        found: Named::default(),
        headers: Vec::new(),
        meant: Meant::default(),
        methods: HashMap::new(),
        of_traits: Vec::new(),
    };
    if let Root::Code(id) | Root::ItemsInGraph(id) = code.root {
        let start = walk.scope.owner(id)?;
        walk.meant.roots.push(start);
    }
    for param in &code.params {
        walk.pat(param.pat)?;
    }
    match code.root {
        Root::Code(id) | Root::ItemsInGraph(id) => walk.expr(id)?,
        Root::Unread => {}
    }
    Ok(walk)
}

impl<'a, 'g> Walk<'_, '_, 'a, 'g> {
    fn within(&mut self, read: impl FnOnce(&mut Self) -> Done) -> Done {
        let known = self.scope.ribs.len();
        read(self)?;
        self.scope.ribs.truncate(known);
        Ok(())
    }

    fn all<T: Copy>(&mut self, parts: &[T], mut read: impl FnMut(&mut Self, T) -> Done) -> Done {
        parts.iter().try_for_each(|part| read(self, *part))
    }

    fn add(&mut self, place: BodyPlace, kind: UseKind, path: Vec<&'g str>, leads: Leads) {
        let Leads {
            found, mut gaps, ..
        } = leads;
        // What the constant holds runs.
        let is_value = |lead: &Lead| match lead.to {
            LeadTo::Item(id) => matches!(
                id,
                BodyTargetId::Const(_) | BodyTargetId::AssocConst(_) | BodyTargetId::Static(_)
            ),
            _ => false,
        };
        if kind == UseKind::Call && found.iter().any(is_value) {
            gaps.push(BodyCause::OfValue);
        }
        self.found.uses.push(CodeUse {
            place,
            kind,
            path,
            leads: Answer::new(found, gaps),
        });
    }

    fn path(&mut self, id: PathId, kind: UseKind, namespace: Namespace) -> Done {
        let path = &self.code[id];
        let meaning = self.scope.meaning(id, kind, namespace)?;
        if let Meaning::Local(local) = meaning {
            self.found.locals.push((id, local));
        }
        let leads = match meaning {
            Meaning::Leads(leads) => leads,
            // `run()` for a parameter `run`
            Meaning::Local(_) | Meaning::NoItem if kind == UseKind::Call => {
                Leads::gap(BodyCause::OfValue)
            }
            // `N` for a `const N: usize`
            Meaning::NoItem if kind == UseKind::Value => {
                self.meant.values.insert(id, Err(TypeGap::Written));
                return self.parts_of_path(id);
            }
            Meaning::Local(_) | Meaning::NoItem => return self.parts_of_path(id),
        };
        match kind {
            UseKind::Value | UseKind::Call => {
                let in_code = match &leads.found[..] {
                    [
                        Lead {
                            to: LeadTo::InCode, ..
                        },
                    ] => self.scope.value_in_code(id)?,
                    _ => None,
                };
                let value = match in_code {
                    Some(value) => Ok(value),
                    None => self.scope.value(id, &leads, kind == UseKind::Call)?,
                };
                self.meant.values.insert(id, value);
            }
            UseKind::Literal | UseKind::Pattern => {
                let own = self.scope.constructor(id, &leads, namespace)?;
                self.meant.constructors.insert(id, own);
            }
            UseKind::Type
            | UseKind::Impl
            | UseKind::MethodCall
            | UseKind::MacroCall
            | UseKind::Operator => {}
        }
        let written = self.scope.written(path);
        self.add(self.code.place_of(id), kind, written, leads);
        self.parts_of_path(id)
    }

    /// The types in a path.
    fn parts_of_path(&mut self, id: PathId) -> Done {
        let path = &self.code[id];
        match path.start {
            PathStart::Type(of) | PathStart::Trait { of, .. } => self.ty(of)?,
            PathStart::Names | PathStart::Colons => {}
        }
        for (_, args) in path.args.iter().flatten() {
            match args {
                Args::Angles(args) => self.args(args)?,
                Args::Function { params, output } => {
                    self.all(params, Self::ty)?;
                    self.all(output.as_slice(), Self::ty)?;
                }
            }
        }
        Ok(())
    }

    fn args(&mut self, args: &'g [Arg]) -> Done {
        for arg in args {
            match arg {
                Arg::Type(id) | Arg::IsType(_, id) => self.ty(*id)?,
                Arg::Const(id) | Arg::IsConst(_, id) => self.constant(*id, UNREAD)?,
                Arg::Has(_, traits) => self.traits(traits)?,
                // In `Code::unread`
                Arg::Unread => {}
            }
        }
        Ok(())
    }

    fn traits(&mut self, traits: &[PathId]) -> Done {
        self.all(traits, |walk, id| {
            walk.path(id, UseKind::Type, Namespace::Type)
        })
    }

    fn ty(&mut self, id: TypeRefId) -> Done {
        match &self.code[id] {
            TypeRef::Path(path) => self.path(*path, UseKind::Type, Namespace::Type),
            TypeRef::Ref { of, .. } | TypeRef::Pointer { of, .. } | TypeRef::Slice(of) => {
                self.ty(*of)
            }
            TypeRef::Tuple(parts) => self.all(parts, Self::ty),
            TypeRef::Array { of, len } => {
                self.ty(*of)?;
                self.constant(*len, Ty::Builtin("usize"))
            }
            TypeRef::Function { params, output } => {
                self.all(params, Self::ty)?;
                self.all(output.as_slice(), Self::ty)
            }
            TypeRef::Dyn(traits) | TypeRef::Impl(traits) => self.traits(traits),
            TypeRef::Macro(call) => self.macro_call(*call),
            TypeRef::Never | TypeRef::Infer | TypeRef::Unread => Ok(()),
        }
    }

    /// Code that has a value of its own, apart from what is around it.
    fn constant(&mut self, id: ExprId, output: Ty) -> Done {
        self.start(id, Vec::new(), output)?;
        self.expr(id)
    }

    fn start(&mut self, body: ExprId, params: Vec<(PatId, Ty)>, output: Ty) -> Done {
        let site = self.scope.site()?;
        self.meant.roots.push(CodeStart {
            site,
            params,
            body,
            output,
        });
        Ok(())
    }

    /// A type that says what a value is.
    fn ty_of_value(&mut self, id: TypeRefId) -> Done {
        self.meant.types.insert(id, self.scope.type_of(id)?);
        self.ty(id)
    }

    /// The type that an impl is for.
    fn subject(&mut self, id: TypeRefId) -> Done {
        match &self.code[id] {
            TypeRef::Path(path) => self.path(*path, UseKind::Impl, Namespace::Type),
            TypeRef::Ref { of, .. } | TypeRef::Pointer { of, .. } | TypeRef::Slice(of) => {
                self.subject(*of)
            }
            TypeRef::Tuple(_)
            | TypeRef::Array { .. }
            | TypeRef::Function { .. }
            | TypeRef::Dyn(_)
            | TypeRef::Impl(_)
            | TypeRef::Macro(_)
            | TypeRef::Never
            | TypeRef::Infer
            | TypeRef::Unread => self.ty(id),
        }
    }

    fn macro_call(&mut self, id: MacroCallId) -> Done {
        let call = &self.code[id];
        match call.made {
            Expanded::Expr(made) => self.expr(made),
            Expanded::Pat(made) => self.pat(made),
            Expanded::Type(made) => self.ty(made),
            // The block has them.
            Expanded::Statements => Ok(()),
            Expanded::Not(_) => {
                self.not_expanded(call.path, self.code.place_of(id), BodyCause::MacroCall);
                Ok(())
            }
        }
    }

    fn not_expanded(&mut self, path: PathId, place: BodyPlace, cause: BodyCause) {
        let path = self.scope.written(&self.code[path]);
        let leads = Leads::gap(cause);
        self.add(place, UseKind::MacroCall, path, leads);
    }

    /// The impls that a derive makes for an item in the code have no nodes, so what they run is a gap here.
    fn derive(&mut self, id: PathId) -> Done {
        let names = &self.code[id].names;
        let name = names.last().map(|name| self.code.text(*name));
        let derive = match name.and_then(BuiltinDerive::from_name) {
            Some(derive) => match self.scope.meaning(id, UseKind::Type, Namespace::Type)? {
                Meaning::Leads(leads) if leads.is_of_std() => Some(derive),
                Meaning::Leads(_) | Meaning::Local(_) | Meaning::NoItem => None,
            },
            None => None,
        };
        let cause = match derive {
            // Their impls have no code.
            Some(BuiltinDerive::Copy | BuiltinDerive::Eq) => return Ok(()),
            Some(_) => BodyCause::Derived,
            None => BodyCause::MacroCall,
        };
        self.not_expanded(id, self.code.place_of(id), cause);
        Ok(())
    }

    // ---- Patterns ----

    /// The names of the pattern hold from here on.
    fn pat(&mut self, id: PatId) -> Done {
        match &self.code[id] {
            Pat::Bind {
                local,
                is_plain,
                inner,
            } => {
                let name = self.code[*local].name;
                if *is_plain && let Some(leads) = self.scope.constant_at(name)? {
                    let place = self.code.place_of(id);
                    let path = vec![self.code.text(name)];
                    self.add(place, UseKind::Pattern, path, leads);
                    self.meant.constants.push(id);
                    return Ok(());
                }
                self.all(inner.as_slice(), Self::pat)?;
                self.scope.ribs.push(Rib::Local(*local));
                Ok(())
            }
            Pat::Path(path) => self.path(*path, UseKind::Pattern, Namespace::Value),
            Pat::TupleStruct(path, parts) => {
                self.path(*path, UseKind::Pattern, Namespace::Value)?;
                self.all(parts, Self::pat)
            }
            Pat::Struct(path, fields) => {
                self.path(*path, UseKind::Pattern, Namespace::Type)?;
                self.all(fields, |walk, (_, pat)| walk.pat(pat))
            }
            Pat::Tuple(parts) | Pat::Slice(parts) | Pat::Or(parts) => self.all(parts, Self::pat),
            Pat::Ref(inner) => self.pat(*inner),
            Pat::Value(value) => self.end_of_range(*value),
            Pat::Range { start, end, .. } => {
                self.all(start.as_slice(), Self::end_of_range)?;
                self.all(end.as_slice(), Self::end_of_range)
            }
            Pat::Typed(inner, ty) => {
                self.ty_of_value(*ty)?;
                self.pat(*inner)
            }
            Pat::Macro(call) => self.macro_call(*call),
            Pat::Wild | Pat::Rest | Pat::Unread => Ok(()),
        }
    }

    fn end_of_range(&mut self, id: ExprId) -> Done {
        match &self.code[id] {
            Expr::Path(path) => self.path(*path, UseKind::Pattern, Namespace::Value),
            _ => self.expr(id),
        }
    }

    // ---- Expressions ----

    fn expr(&mut self, id: ExprId) -> Done {
        let code = self.code;
        match &code[id] {
            Expr::Path(path) => {
                let at = self.found.uses.len();
                self.path(*path, UseKind::Value, Namespace::Value)?;
                if let Some(CodeUse {
                    kind: UseKind::Value,
                    leads: Answer::All(leads),
                    ..
                }) = self.found.uses.get(at)
                    && let [
                        Lead {
                            how: How::AnyImpl, ..
                        },
                    ] = leads[..]
                {
                    self.of_traits.push(OfTrait {
                        at,
                        id,
                        path: *path,
                        site: self.scope.site()?,
                    });
                }
                Ok(())
            }
            Expr::Block(_, block) => self.block(*block),
            // The names of a condition hold in the rest of it and in the block, but not after `else`.
            Expr::If {
                condition,
                then,
                other,
            } => {
                self.within(|walk| {
                    walk.expr(*condition)?;
                    walk.expr(*then)
                })?;
                self.all(other.as_slice(), Self::expr)
            }
            Expr::Let { pat, value } => {
                self.expr(*value)?;
                self.pat(*pat)
            }
            Expr::Loop { body, .. } => self.expr(*body),
            Expr::While {
                condition, body, ..
            } => self.within(|walk| {
                walk.expr(*condition)?;
                walk.expr(*body)
            }),
            Expr::For(own) => {
                let own = &code[*own];
                self.expr(own.over)?;
                let place = code.sign(id);
                let runs = [
                    "std::iter::IntoIterator::into_iter",
                    "std::iter::Iterator::next",
                ];
                self.operator(place, &runs);
                self.within(|walk| {
                    walk.pat(own.pat)?;
                    walk.expr(own.body)
                })
            }
            Expr::Match { of, arms } => {
                self.expr(*of)?;
                for arm in arms {
                    self.within(|walk| {
                        walk.pat(arm.pat)?;
                        walk.all(arm.guard.as_slice(), Self::expr)?;
                        walk.expr(arm.body)
                    })?;
                }
                Ok(())
            }
            Expr::Call(call) => {
                let call = &code[*call];
                match &code[call.callee] {
                    Expr::Path(path) => self.path(*path, UseKind::Call, Namespace::Value)?,
                    // `(self.run)()`, and `make()()`, whose place is the second `(`.
                    callee => {
                        self.expr(call.callee)?;
                        let (place, path) = match callee {
                            Expr::Field { name, .. }
                                if !code.text(*name).starts_with(char::is_numeric) =>
                            {
                                (code.sign(call.callee), vec![code.text(*name)])
                            }
                            _ => (code.sign(id), Vec::new()),
                        };
                        self.add(place, UseKind::Call, path, Leads::gap(BodyCause::OfValue));
                    }
                }
                self.all(&call.args, Self::expr)
            }
            Expr::MethodCall(method) => {
                let call = &code[*method];
                self.expr(call.of)?;
                let path = vec![code.text(call.name)];
                let leads = Leads::gap(BodyCause::NeedsTypes);
                self.methods.insert(*method, self.found.uses.len());
                self.add(code.sign(id), UseKind::MethodCall, path, leads);
                if let Some(types) = &call.types {
                    let args = self.scope.arguments(types)?;
                    self.meant.args.insert(*method, args);
                    self.args(types)?;
                }
                self.all(&call.args, Self::expr)
            }
            Expr::Operator(own) => {
                let own = &code[*own];
                self.expr(own.of)?;
                self.operator(code.sign(id), runs_for(own.kind));
                self.all(own.other.as_slice(), Self::expr)
            }
            Expr::Lazy(_, left, right) => {
                self.expr(*left)?;
                self.expr(*right)
            }
            Expr::Struct { path, fields, rest } => {
                self.path(*path, UseKind::Literal, Namespace::Type)?;
                self.all(fields, |walk, (_, value)| walk.expr(value))?;
                self.all(rest.as_slice(), Self::expr)
            }
            Expr::Field { of, .. } | Expr::Ref { of, .. } => self.expr(*of),
            Expr::Assign { to, value } => {
                self.taken_apart(*to)?;
                self.expr(*to)?;
                self.expr(*value)
            }
            Expr::Cast { of, to } => {
                self.expr(*of)?;
                self.ty_of_value(*to)
            }
            Expr::Closure(own) => self.within(|walk| {
                walk.params(&own.params)?;
                walk.all(own.output.as_slice(), Self::ty_of_value)?;
                walk.expr(own.body)
            }),
            Expr::Tuple(parts) | Expr::Array(parts) => self.all(parts, Self::expr),
            Expr::Repeat { value, len } => {
                self.expr(*value)?;
                self.expr(*len)
            }
            Expr::Range { start, end, .. } => {
                self.all(start.as_slice(), Self::expr)?;
                self.all(end.as_slice(), Self::expr)
            }
            Expr::Return(value) | Expr::Break { value, .. } | Expr::Yield(value) => {
                self.all(value.as_slice(), Self::expr)
            }
            Expr::Macro(call) => self.macro_call(*call),
            // The last is in `Code::unread`.
            Expr::Literal(_) | Expr::Continue { .. } | Expr::Underscore | Expr::Unread => Ok(()),
        }
    }

    /// `Pair(a, b) = pair;` takes a `Pair` apart, as a pattern does.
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
                        self.scope
                            .meaning(*path, UseKind::Pattern, Namespace::Value)?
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
    fn operator(&mut self, place: BodyPlace, runs: &[&'static str]) {
        let found = runs.iter().map(|path| Lead {
            how: How::AnyImpl,
            to: LeadTo::Std(path),
        });
        let leads = Leads {
            found: found.collect(),
            ..Leads::default()
        };
        self.add(place, UseKind::Operator, Vec::new(), leads);
    }

    fn params(&mut self, params: &[Param]) -> Done {
        self.all(params, |walk, param| {
            walk.all(param.ty.as_slice(), Self::ty_of_value)?;
            walk.pat(param.pat)
        })
    }

    // ---- Blocks and items ----

    fn block(&mut self, id: BlockId) -> Done {
        let Block {
            items,
            // Looked up when a name asks for them.
            imports: _,
            statements,
            made_names: _,
        } = &self.code[id];
        self.within(|walk| {
            walk.scope.ribs.push(Rib::Block(id));
            let site = walk.scope.site()?;
            walk.meant.sites.insert(id, site);
            for item in items {
                walk.item(item)?;
            }
            for statement in statements {
                match statement {
                    Statement::Let {
                        pat,
                        ty,
                        value,
                        other,
                    } => {
                        walk.all(ty.as_slice(), Self::ty_of_value)?;
                        walk.all(value.as_slice(), Self::expr)?;
                        walk.all(other.as_slice(), Self::expr)?;
                        walk.pat(*pat)?;
                    }
                    Statement::Expr { code, .. } => walk.expr(*code)?,
                    Statement::Macro(id) => walk.scope.ribs.push(Rib::Macro(*id)),
                }
            }
            Ok(())
        })
    }

    /// An item in the code. What it does counts for the owner.
    fn item(&mut self, item: &'g Item) -> Done {
        self.within(|walk| {
            walk.scope.ribs.push(Rib::Wall);
            walk.inner_item(item)
        })
    }

    /// The same for an item of a trait or impl, which sees the parameters and the `Self` of that.
    fn inner_item(&mut self, item: &'g Item) -> Done {
        let Item {
            name: _,
            derives,
            generics,
            kind,
        } = item;
        self.all(derives, Self::derive)?;

        self.within(|walk| {
            walk.scope.ribs.push(Rib::Params(&generics.params));
            if let ItemKind::Impl { .. } | ItemKind::Trait { .. } = kind {
                walk.scope.ribs.push(Rib::Header(item));
            }
            walk.all(&generics.bounds, |walk, (of, of_trait)| {
                walk.ty(of)?;
                walk.traits(&[of_trait])
            })?;
            match kind {
                ItemKind::Function(Function {
                    is_async: _,
                    is_unsafe: _,
                    params,
                    output,
                    body,
                }) => {
                    walk.params(params)?;
                    walk.all(output.as_slice(), Self::ty)?;
                    if let Some(body) = body {
                        let mut types = Vec::new();
                        for Param { pat, ty } in params {
                            let ty = ty.map_or(Ok(UNREAD), |ty| walk.scope.type_of(ty))?;
                            types.push((*pat, ty));
                        }
                        let output = output.map(|ty| walk.scope.type_of(ty)).transpose()?;
                        walk.start(*body, types, output.unwrap_or(Ty::unit()))?;
                    }
                    walk.all(body.as_slice(), Self::expr)
                }
                ItemKind::Value { ty, value } => {
                    walk.ty(*ty)?;
                    let ty = walk.scope.type_of(*ty)?;
                    walk.all(value.as_slice(), |walk, id| walk.constant(id, ty.clone()))
                }
                ItemKind::Struct { fields, .. } | ItemKind::Union(fields) => {
                    walk.all(fields, |walk, field| walk.ty(field.ty))
                }
                ItemKind::Enum(variants) => {
                    for variant in variants {
                        walk.all(&variant.fields, |walk, field| walk.ty(field.ty))?;
                        walk.all(variant.value.as_slice(), |walk, id| {
                            walk.constant(id, UNREAD)
                        })?;
                    }
                    Ok(())
                }
                ItemKind::Type { ty } => walk.all(ty.as_slice(), Self::ty),
                ItemKind::Trait { above, items } => {
                    walk.traits(above)?;
                    items.iter().try_for_each(|item| walk.inner_item(item))
                }
                ItemKind::Impl {
                    of_trait,
                    of,
                    items,
                } => {
                    walk.all(of_trait.as_slice(), |walk, id| {
                        walk.path(id, UseKind::Impl, Namespace::Type)
                    })?;
                    walk.subject(*of)?;
                    let (of_trait, self_type) = walk.scope.header(*of_trait, *of)?;
                    walk.headers.push(Header {
                        item,
                        of_trait,
                        self_type,
                    });

                    items.iter().try_for_each(|item| walk.inner_item(item))
                }
                ItemKind::Module(block) => {
                    walk.scope.ribs.push(Rib::Module);
                    // Only macro calls that make items
                    let calls = walk.code[*block].statements.iter();
                    walk.meant
                        .item_calls
                        .extend(calls.filter_map(|call| match call {
                            Statement::Expr { code, .. } => Some(*code),
                            _ => None,
                        }));
                    walk.block(*block)
                }
                ItemKind::ExternCrate { .. } | ItemKind::Foreign(_) | ItemKind::Unread => Ok(()),
            }
        })
    }
}

/// What the operator calls, if the type is not one of the language.
fn runs_for(kind: OperatorKind) -> &'static [&'static str] {
    use crate::parser::code::MathOp::*;
    match kind {
        OperatorKind::Deref => &["std::ops::Deref::deref", "std::ops::DerefMut::deref_mut"],
        OperatorKind::Not => &["std::ops::Not::not"],
        OperatorKind::Neg => &["std::ops::Neg::neg"],
        OperatorKind::Index => &["std::ops::Index::index", "std::ops::IndexMut::index_mut"],
        OperatorKind::Try => &[
            "std::ops::Try::branch",
            "std::ops::FromResidual::from_residual",
        ],
        OperatorKind::Await => &[
            "std::future::IntoFuture::into_future",
            "std::future::Future::poll",
        ],
        OperatorKind::Math(Add) => &["std::ops::Add::add"],
        OperatorKind::Math(Sub) => &["std::ops::Sub::sub"],
        OperatorKind::Math(Mul) => &["std::ops::Mul::mul"],
        OperatorKind::Math(Div) => &["std::ops::Div::div"],
        OperatorKind::Math(Rem) => &["std::ops::Rem::rem"],
        OperatorKind::Math(BitXor) => &["std::ops::BitXor::bitxor"],
        OperatorKind::Math(BitAnd) => &["std::ops::BitAnd::bitand"],
        OperatorKind::Math(BitOr) => &["std::ops::BitOr::bitor"],
        OperatorKind::Math(Shl) => &["std::ops::Shl::shl"],
        OperatorKind::Math(Shr) => &["std::ops::Shr::shr"],
        OperatorKind::MathAssign(Add) => &["std::ops::AddAssign::add_assign"],
        OperatorKind::MathAssign(Sub) => &["std::ops::SubAssign::sub_assign"],
        OperatorKind::MathAssign(Mul) => &["std::ops::MulAssign::mul_assign"],
        OperatorKind::MathAssign(Div) => &["std::ops::DivAssign::div_assign"],
        OperatorKind::MathAssign(Rem) => &["std::ops::RemAssign::rem_assign"],
        OperatorKind::MathAssign(BitXor) => &["std::ops::BitXorAssign::bitxor_assign"],
        OperatorKind::MathAssign(BitAnd) => &["std::ops::BitAndAssign::bitand_assign"],
        OperatorKind::MathAssign(BitOr) => &["std::ops::BitOrAssign::bitor_assign"],
        OperatorKind::MathAssign(Shl) => &["std::ops::ShlAssign::shl_assign"],
        OperatorKind::MathAssign(Shr) => &["std::ops::ShrAssign::shr_assign"],
        OperatorKind::Equal(true) => &["std::cmp::PartialEq::eq"],
        // The defaults in these traits call the second one.
        OperatorKind::Equal(false) => &["std::cmp::PartialEq::ne", "std::cmp::PartialEq::eq"],
        OperatorKind::Order(OrderOp::Less) => &[
            "std::cmp::PartialOrd::lt",
            "std::cmp::PartialOrd::partial_cmp",
        ],
        OperatorKind::Order(OrderOp::LessEqual) => &[
            "std::cmp::PartialOrd::le",
            "std::cmp::PartialOrd::partial_cmp",
        ],
        OperatorKind::Order(OrderOp::Greater) => &[
            "std::cmp::PartialOrd::gt",
            "std::cmp::PartialOrd::partial_cmp",
        ],
        OperatorKind::Order(OrderOp::GreaterEqual) => &[
            "std::cmp::PartialOrd::ge",
            "std::cmp::PartialOrd::partial_cmp",
        ],
    }
}
