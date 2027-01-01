//! One walk over the code of an owner, with the scopes that hold at each place.
//!
//! Each `match` names every kind of part, so that a new one cannot be forgotten.

use super::names::{Leads, Meaning, Names, Rib, Scope, Site, UNREAD};
use super::steps::{self, CodeStep, Places};
use super::types::{self, CodeStart, CodeTypes, Meant, OfTrait, Typed, What};
use super::*;
use crate::parser::bodies::BodyPlace;
use crate::parser::code::{
    Arg, Args, Block, BlockId, Code, Expanded, Expr, ExprId, Function, Item, ItemKind, LocalId,
    MacroCallId, MethodCallId, Param, Pat, PatId, PathId, PathStart, Root, Statement, TypeRef,
    TypeRefId,
};
use crate::resolve::impls::Ran;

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
    /// The same for each path that is called or named as a value, where a function outside or in the code of `std` is meant.
    paths: HashMap<PathId, usize>,
    /// The same for each operator and `for`.
    operators: HashMap<ExprId, usize>,
}

/// See [`BodyReport`].
#[derive(Default)]
pub(super) struct Named<'g> {
    pub(super) uses: Vec<CodeUse<'g>>,
    pub(super) locals: Vec<(PathId, LocalId)>,
    pub(super) types: CodeTypes,
    /// Only while the code of `std` is read.
    pub(super) steps: Option<Vec<CodeStep>>,
    pub(super) std_runs: Option<Box<StdRuns>>,
}

/// The uses in the order of the text.
pub(super) fn uses_in<'g, 'a>(
    names: &Names<'_, 'a>,
    site: Site<'_>,
    code: &'g Code,
) -> Result<Named<'g>, SynParserError> {
    let mut walk = tracing::trace_span!("index/read code/bodies/names in bodies")
        .in_scope(|| walk_of(names, site, code))?;
    let mut typed = {
        let _held = tracing::trace_span!("index/read code/bodies/held values").entered();
        walk.meant.locals = walk.found.locals.iter().copied().collect();
        walk.meant.held = dropped::values_of(code, &walk.found.uses);
        drop(_held);
        tracing::trace_span!("index/read code/bodies/types in bodies")
            .in_scope(|| types::types_in(names.impls, code, &walk.meant))?
    };
    let _leads = tracing::trace_span!("index/read code/bodies/where names lead").entered();
    let mut found = walk.found;
    for (id, meant) in std::mem::take(&mut typed.methods) {
        let own = &mut found.uses[walk.methods[&id]];
        let name = code.text(code[id].name);
        let Leads { found, gaps, .. } = walk.scope.leads_of(meant, name, typed.types.gaps());
        own.leads = Answer::new(found, gaps);
    }
    let places = Places {
        paths: &walk.paths,
        methods: &walk.methods,
    };
    let is_source = names.impls.reads_source();
    if is_source {
        found.steps = steps::steps_of(names.impls, &found.uses, &typed, &places);
    }
    if names.impls.lists_runs() {
        found.std_runs = Some(Box::new(StdRuns::of(
            (names.impls, &walk.scope),
            (&typed.types, &typed.unwritten),
            &found.uses,
        )?));
    }
    let mut drops = Drops::default();
    for own in std::mem::take(&mut typed.unwritten) {
        let runs = (own.runs, own.is_choice);
        let leads = walk.scope.leads_of_all(runs, typed.types.gaps());
        let kind = match own.what {
            What::Operator(at) => {
                found.uses[walk.operators[&at]].leads = leads;
                continue;
            }
            What::Deref => UseKind::Deref,
            What::Drop => {
                drops.add(&mut found.uses, own.place, leads);
                continue;
            }
        };
        found.uses.push(CodeUse {
            place: own.place,
            kind,
            path: Vec::new(),
            leads,
        });
    }
    for (path, args) in &typed.of_traits {
        if let Some(OfTrait { at, site }) = walk.meant.of_traits.get(path)
            && let Some(Ok(types::Named::Item(own))) = walk.meant.values.get(path)
            && let Some(name) = code[*path].names.last()
            && let args = typed.types.answers(args)
            && let Some(lead) =
                (walk.scope).lead_of_impl(site, &own.scheme, args, code.text(*name))?
        {
            // The value of a const can still be unknown.
            match &mut found.uses[*at].leads {
                Answer::All(leads) => *leads = vec![lead],
                Answer::AtLeast(some) => some.found = vec![lead],
            }
        }
    }
    for own in &typed.any_impls {
        let args = typed.types.answers(&own.args);
        let name = code.text(code[own.id].name);
        let leads = &mut found.uses[walk.methods[&own.id]].leads;
        if let Answer::All(leads) = leads
            && let [
                Lead {
                    how: How::AnyImpl, ..
                },
            ] = leads[..]
            && let Some(lead) = (walk.scope).lead_of_impl(&own.site, &own.scheme, args, name)?
        {
            *leads = vec![lead];
        }
    }
    let ran = match is_source {
        true => Vec::new(),
        false => ran_by_std(names.impls, &typed, &places, &found.uses)?,
    };
    for (at, ran) in ran {
        let one = &mut found.uses[at];
        let Answer::All(leads) = &mut one.leads else {
            unreachable!("only those with one lead are asked");
        };
        let itself = Lead {
            how: How::Quiet,
            to: leads.remove(0).to,
        };
        *leads = walk.scope.leads_to(ran.methods, How::One);
        leads.retain(|lead| *lead != itself);
        leads.insert(0, itself);
        if !ran.dropped.is_empty() {
            // Whether the value is still there then is not known, as for a value of the code itself.
            let leads = walk.scope.leads_to(ran.dropped, How::OneOf);
            let place = one.place;
            drops.add(&mut found.uses, place, Answer::All(leads));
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

/// Where the uses of the kind [`UseKind::Drop`] are. Each place has one.
#[derive(Default)]
struct Drops {
    places: HashMap<BodyPlace, usize>,
}

impl Drops {
    fn add(
        &mut self,
        uses: &mut Vec<CodeUse<'_>>,
        place: BodyPlace,
        leads: Answer<Vec<Lead>, BodyCause>,
    ) {
        let Some(at) = self.places.get(&place) else {
            self.places.insert(place, uses.len());
            uses.push(CodeUse {
                place,
                kind: UseKind::Drop,
                path: Vec::new(),
                leads,
            });
            return;
        };
        let parts = |leads: Answer<Vec<Lead>, BodyCause>| match leads {
            Answer::All(leads) => (leads, Vec::new()),
            Answer::AtLeast(some) => (some.found.clone(), some.gaps().to_vec()),
        };
        let own = &mut uses[*at].leads;
        let (mut found, mut gaps) = parts(own.clone());
        let (more, others) = parts(leads);
        found.extend(more.into_iter().filter(|lead| !own_has(own, lead)));
        gaps.extend(others);
        *own = Answer::new(found, gaps);
    }
}

fn own_has(own: &Answer<Vec<Lead>, BodyCause>, lead: &Lead) -> bool {
    match own {
        Answer::All(leads) => leads.contains(lead),
        Answer::AtLeast(some) => some.found.contains(lead),
    }
}

/// What the functions of `std` run that the code calls or names, each with the number of its use, as far as it is known. The
/// others stay as they are.
fn ran_by_std(
    impls: &Impls<'_>,
    typed: &Typed<'_>,
    places: &Places<'_>,
    uses: &[CodeUse<'_>],
) -> Result<Vec<(usize, Ran)>, SynParserError> {
    let mut all = Vec::new();
    for own in &typed.handed {
        let Some(at) = places.of(own.at) else {
            continue;
        };
        let Answer::All(leads) = &uses[at].leads else {
            continue;
        };
        let [
            Lead {
                how: How::One | How::AnyImpl,
                to: LeadTo::Outside(_),
            },
        ] = &leads[..]
        else {
            continue;
        };
        let args = typed.types.answers(&own.args);
        let args = args.into_iter().map(|arg| match arg {
            Answer::All(arg) => Some(arg),
            Answer::AtLeast(_) => None,
        });
        if let Some(ran) = impls.ran_by(&own.site, &own.scheme, args.collect())? {
            all.push((at, ran));
        }
    }
    Ok(all)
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
        paths: HashMap::new(),
        operators: HashMap::new(),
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
                let ty = self.scope.param_type(id)?;
                let ty = ty.map(types::Named::Is).ok_or(TypeGap::Written);
                self.meant.values.insert(id, ty);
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
                if let [
                    Lead {
                        how: How::AnyImpl, ..
                    },
                ] = leads.found[..]
                    && leads.gaps.is_empty()
                {
                    let at = self.found.uses.len();
                    let site = self.scope.site()?;
                    self.meant.of_traits.insert(id, OfTrait { at, site });
                }
                self.meant.values.insert(id, value);
                // A const has gaps, and the function is asked for only where all is known.
                if let [lead] = &leads.found[..]
                    && (matches!(lead.to, LeadTo::Outside(_)) || self.scope.reads_source())
                {
                    self.paths.insert(id, self.found.uses.len());
                }
            }
            UseKind::Literal | UseKind::Pattern => {
                let own = self.scope.constructor(id, &leads, namespace)?;
                self.meant.constructors.insert(id, own);
            }
            UseKind::Type
            | UseKind::Impl
            | UseKind::MethodCall
            | UseKind::MacroCall
            | UseKind::Operator
            | UseKind::Deref
            | UseKind::Drop => {}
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
                Args::Function { params, output, .. } => {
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
            TypeRef::Function { params, output, .. } => {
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
            Expr::Path(path) => self.path(*path, UseKind::Value, Namespace::Value),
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
                self.operator(id);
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
                self.operator(id);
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
                self.meant.lengths.insert(*len, self.scope.constant(*len)?);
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

    /// An operator or `for`. What it runs comes with the types.
    fn operator(&mut self, id: ExprId) {
        let leads = Leads::gap(BodyCause::NeedsTypes);
        self.operators.insert(id, self.found.uses.len());
        self.add(self.code.sign(id), UseKind::Operator, Vec::new(), leads);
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
            number: _,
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
                ItemKind::ExternCrate { .. }
                | ItemKind::Foreign(_)
                | ItemKind::InGraph { .. }
                | ItemKind::Unread => Ok(()),
            }
        })
    }
}
