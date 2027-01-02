//! What ploke says about the type of each expression, beside [`super::types`].

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};

use itertools::Itertools;
use ploke_core::Answer;
use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::bodies::{BodyPlace, UseKind};
use syn_parser::parser::code::{BlockKind, Code, Expr, ExprId, OperatorKind, Origin, Pat};
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::{
    AnyNodeId, GenericParamNodeId, GraphNode, OrdinaryTypeDefId, TypeDefNode,
};
use syn_parser::parser::types::GenericParamNode;
use syn_parser::resolve::impls::{Arg, CodeOf, Const, Impls, ParamKey, Ty, TypeKey};
use syn_parser::resolve::type_resolution_v2::bodies::{
    BodyCause, BodyReport, CodeUse, How, LeadTo, TypeGap,
};
use syn_parser::resolve::unresolved::Cause;

use super::bodies::Place;
use super::shape::{Fit, Hidden, IN_IMPL, Shape};
use super::types::{Step, Typed, Types};

/// The label of a type that ploke must know and does not.
pub const FAULT: &str = "fault in types";
const NAME: &str = "name";
const PARAM: &str = "parameter";
const LOCAL: &str = "local name";

/// The type of an expression or name.
#[derive(Debug, Clone)]
pub struct Said {
    /// What is written there: `x.name()`, `literal`.
    pub kind: &'static str,
    pub ty: Shape,
    /// The cause of each hole, and which hole of the package it is.
    pub gaps: Vec<(&'static str, HoleId)>,
    /// In words why nobody knows a method or field.
    pub doubt: Option<String>,
    /// The rules of `design-inference.md` that gave it, in words. Empty if it is written there, or follows from its parts.
    pub rules: String,
    /// The types that this one follows from are known: of `x` in `x.name()`.
    pub is_first: bool,
    /// What each `*` calls that the compiler adds.
    pub derefs: Runs,
    /// What the operator calls, if it is one. Not for `?` and `.await`, which are several calls.
    pub operator: Option<Runs>,
    /// The type that is forgotten where the value is converted, and what is left of it. `Some(None)` if ploke does not know
    /// whether there is one.
    pub erased: Option<Option<(Shape, Shape)>>,
}

/// The names of the functions that run somewhere, and not in code of `std` that runs there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Runs {
    names: Vec<String>,
    is_open: bool,
    /// Only some of them, and it is not known which.
    is_choice: bool,
}

/// What ploke says of something that runs without being written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Judged {
    Same,
    /// It is one of several.
    Listed,
    Open,
    Wrong,
}

impl Runs {
    fn of(one: &CodeUse<'_>, names: &HashMap<AnyNodeId, String>) -> Self {
        let (found, is_open) = match &one.leads {
            Answer::All(found) => (found, false),
            Answer::AtLeast(some) => (&some.found, true),
        };
        let named = found.iter().filter_map(|lead| match &lead.to {
            LeadTo::Item(id) | LeadTo::Elsewhere(id) => names.get(&AnyNodeId::from(*id)).cloned(),
            LeadTo::Outside(path) => path.last().cloned(),
            LeadTo::InCode | LeadTo::Foreign(_) => None,
        });
        Self {
            names: named.collect(),
            is_open,
            is_choice: found.iter().any(|lead| lead.how == How::OneOf),
        }
    }

    /// `is_exact`: no other `deref` may be there. What code of `std` runs in turn stands in the same list, such as the `clone`
    /// of ours for a `Cow`.
    fn judge(&self, wanted: &[&str], is_exact: bool) -> Judged {
        let has_all = wanted
            .iter()
            .all(|name| self.names.iter().any(|own| own == name));
        let has_more = match is_exact {
            true => self.names.iter().any(|own| {
                matches!(&own[..], "deref" | "deref_mut") && !wanted.contains(&&own[..])
            }),
            false => wanted.is_empty() && !self.names.is_empty(),
        };
        match (self.is_open, self.is_choice) {
            (true, _) => Judged::Open,
            (_, true) if has_all => Judged::Listed,
            _ if has_all && !has_more => Judged::Same,
            _ => Judged::Wrong,
        }
    }
}

/// The type that a conversion from `ty` to `after` forgets, and what is left: of `Box<Lamp>` and `Box<dyn Shape>` those in
/// the `Box`. The first is `None` if a `*` was added, so that `ty` does not say it. A `dyn Shape` that gets another lifetime is
/// an `Unsize` for rustc too, and forgets nothing.
fn erased_by<'t>(typed: &'t Typed, after: &'t Shape) -> Option<(Option<&'t Shape>, &'t Shape)> {
    if typed.steps.contains(&Step::Function) {
        return Some((Some(&typed.ty), after));
    }
    let is_pointer = matches!(
        (&typed.ty, after),
        (Shape::Function(..), Shape::Function(..))
    );
    if typed.steps.contains(&Step::Pointer) && is_pointer {
        return Some((Some(&typed.ty), after));
    }
    if !typed.steps.contains(&Step::Unsize) {
        return None;
    }
    let inner = |ty: &'t Shape| match ty {
        Shape::Reference(_, of) | Shape::Pointer(_, of) => Some(&**of),
        Shape::Named(_, args) => args.first(),
        _ => None,
    };
    let (mut own, mut left) = (Some(&typed.ty), after);
    while !matches!(left, Shape::Object(_)) {
        // At the end there is a slice, for which only the length of an array is forgotten.
        left = inner(left)?;
        own = own.and_then(inner);
    }
    // `&*x` of a reference has the same type inside.
    let depth = typed.steps.iter().try_fold(0, |depth, step| match step {
        Step::CallsDeref | Step::CallsDerefMut => None,
        Step::Deref => Some(depth - 1),
        Step::Reference | Step::Mutable | Step::Raw => Some(depth + 1),
        _ => Some(depth),
    });
    let own = own.filter(|_| depth == Some(0));
    (own != Some(left)).then_some((own, left))
}

/// What ploke says of the type that is forgotten, beside rustc. `None` if neither has one.
fn judge_erased(typed: &Typed, said: &Said) -> Option<Judged> {
    let wanted = typed
        .after
        .as_ref()
        .and_then(|after| erased_by(typed, after));
    let fits = |rustc: &Shape, ploke: &Shape| rustc.fit(ploke) != Fit::Wrong;
    Some(match (wanted, &said.erased) {
        (None, None) => return None,
        (_, Some(None)) => Judged::Open,
        (Some((from, to)), Some(Some((own, left)))) => {
            match from.is_none_or(|from| fits(from, own)) && fits(to, left) {
                true => Judged::Same,
                false => Judged::Wrong,
            }
        }
        (Some(_), None) | (None, Some(Some(_))) => Judged::Wrong,
    })
}

/// The number of the body, and where the cause is in memory. Equal types share their causes.
pub type HoleId = (usize, usize);

#[derive(Debug, Default)]
pub struct AllSaid {
    bodies: usize,
    /// The bodies in which types contradict each other, and these types.
    pub faults: Vec<String>,
    /// The same in files that no build has. They don't have to compile, so nothing is wrong with ploke there.
    pub faults_off: Vec<String>,
    pub exprs: BTreeMap<Place, Said>,
    pub names: BTreeMap<Place, Said>,
}

/// The names of what stands in types.
pub struct Names<'i, 'a> {
    pub impls: &'i Impls<'a>,
    /// The full path of each type of the package.
    pub types: HashMap<AnyNodeId, String>,
    /// Those of other members of the workspace, each with its crate.
    pub elsewhere: HashMap<AnyNodeId, String>,
    params: HashMap<GenericParamNodeId, String>,
    /// The name of each method, also of the other members.
    pub methods: HashMap<AnyNodeId, String>,
}

/// The methods of a package by their IDs.
pub fn methods_of(graph: &ParsedCodeGraph) -> impl Iterator<Item = (AnyNodeId, String)> + '_ {
    let of_impls = graph.impls().iter().flat_map(|node| &node.methods);
    let of_traits = graph.traits().iter().flat_map(|node| &node.methods);
    let all = of_impls.chain(of_traits);
    all.map(|node| (AnyNodeId::from(node.id), node.name.clone()))
}

impl<'i, 'a> Names<'i, 'a> {
    pub fn new(
        graph: &ParsedCodeGraph,
        impls: &'i Impls<'a>,
        path_of: impl Fn(AnyNodeId) -> Option<String>,
    ) -> Self {
        let types = graph.defined_types().iter();
        let codes: HashMap<_, _> = graph
            .functions()
            .iter()
            .map(|node| {
                let id = AnyNodeId::from(node.id);
                let path = path_of(id).unwrap_or_default();
                (id, format!("{path}::{}", node.name))
            })
            // rustc writes the type and trait before it.
            .chain(methods_of(graph).map(|(id, name)| (id, format!("{IN_IMPL}::{name}"))))
            .collect();
        let in_code = graph.graph.code_blocks.iter().flat_map(|block| {
            let around = codes.get(&block.key.owner.into());
            let items = block.items.iter().map(|item| AnyNodeId::from(*item));
            items.filter_map(move |item| Some((item, around?)))
        });
        let in_code: HashMap<_, _> = in_code.collect();
        let types = types.filter_map(|node| {
            let id = node.any_id();
            let path = match in_code.get(&id) {
                Some(path) => path.to_string(),
                None => path_of(id)?,
            };
            Some((id, format!("{path}::{}", node.name())))
        });
        let mut params = HashMap::new();
        let mut add = |all: &[GenericParamNode]| {
            let named = all.iter();
            params.extend(named.filter_map(|one| Some((one.id, one.kind.name()?.to_string()))));
        };
        for node in graph.defined_types() {
            add(match node {
                TypeDefNode::Struct(node) => &node.generic_params,
                TypeDefNode::Enum(node) => &node.generic_params,
                TypeDefNode::Union(node) => &node.generic_params,
                TypeDefNode::TypeAlias(node) => &node.generic_params,
            });
        }
        graph
            .functions()
            .iter()
            .for_each(|node| add(&node.generic_params));
        for node in graph.impls() {
            add(node.generic_params());
            node.methods
                .iter()
                .for_each(|method| add(&method.generic_params));
        }
        for node in graph.traits() {
            add(&node.generic_params);
            node.methods
                .iter()
                .for_each(|method| add(&method.generic_params));
        }
        Self {
            impls,
            types: types.collect(),
            elsewhere: HashMap::new(),
            params,
            methods: methods_of(graph).collect(),
        }
    }

    fn param(&self, key: &ParamKey) -> String {
        match key {
            ParamKey::Own(id) => self
                .params
                .get(id)
                .cloned()
                .unwrap_or_else(|| id.to_string()),
            ParamKey::SelfOf(_) | ParamKey::Object => "Self".to_string(),
            ParamKey::Std(_) => self.impls.text(&Ty::Param(key.clone())),
        }
    }

    fn args(&self, args: &[Arg]) -> Vec<Shape> {
        let args = args.iter().map(|arg| match arg {
            Arg::Type(ty) => self.shape(ty),
            Arg::Const(value) => self.value(value),
        });
        args.collect()
    }

    fn value(&self, value: &Const) -> Shape {
        match value {
            Const::Param(key) => Shape::Named(self.param(key), Vec::new()),
            Const::Var(_) | Const::Open(_) => Shape::Hole,
            Const::Written(text) => {
                let digits: String = text.chars().filter(|c| *c != '_').collect();
                let end = digits
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(digits.len());
                match digits[..end].is_empty() || digits.starts_with("0x") {
                    true => Shape::Hole,
                    false => Shape::Named(digits[..end].to_string(), Vec::new()),
                }
            }
        }
    }

    pub fn shape(&self, ty: &Ty) -> Shape {
        let boxed = |ty: &Ty| Box::new(self.shape(ty));
        let all = |all: &[Ty]| all.iter().map(|ty| self.shape(ty)).collect_vec();
        match ty {
            Ty::Item(key, args) => {
                let name = match key {
                    TypeKey::Own(id) => {
                        let id = match *id {
                            OrdinaryTypeDefId::Struct(id) => AnyNodeId::from(id),
                            OrdinaryTypeDefId::Enum(id) => id.into(),
                            OrdinaryTypeDefId::Union(id) => id.into(),
                            OrdinaryTypeDefId::TypeAlias(id) => id.into(),
                        };
                        if let Some(name) = self.elsewhere.get(&id) {
                            return Shape::Outside(name.clone(), self.args(args));
                        }
                        self.types
                            .get(&id)
                            .cloned()
                            .unwrap_or_else(|| id.to_string())
                    }
                    TypeKey::Std(_) => self.impls.text(&Ty::Item(*key, Vec::new())),
                };
                Shape::Named(name, self.args(args))
            }
            Ty::Param(key) => Shape::Named(self.param(key), Vec::new()),
            Ty::Var(_) | Ty::Open(_) => Shape::Hole,
            Ty::Builtin(name) => Shape::Named(name.to_string(), Vec::new()),
            Ty::Outside { path, args } => Shape::Outside(path.join("::"), self.args(args)),
            Ty::Reference(is_mut, of) => Shape::Reference(*is_mut, boxed(of)),
            Ty::Pointer(is_mut, of) => Shape::Pointer(*is_mut, boxed(of)),
            Ty::Slice(of) => Shape::Slice(boxed(of)),
            Ty::Array(of, length) => Shape::Array(boxed(of), self.value(length).into()),
            Ty::Tuple(parts) => Shape::Tuple(all(parts)),
            Ty::Function {
                parameters, output, ..
            } => Shape::Function(all(parameters), boxed(output)),
            Ty::Never => Shape::Never,
            Ty::Object(_) => Shape::read(&self.impls.text(ty)).unwrap_or(Shape::Hole),
            Ty::Opaque(..) => Shape::Hidden(Hidden::Opaque, String::new()),
            Ty::Code(own) => match (own.id.of, &self.args(&own.args)[..]) {
                (CodeOf::Closure, [kind, captures]) => {
                    Shape::Closure(kind.clone().into(), captures.clone().into())
                }
                (CodeOf::Async { .. }, [captures]) => {
                    let output = self.shape(&own.output);
                    Shape::Async(output.into(), captures.clone().into())
                }
                (CodeOf::Closure | CodeOf::Async { .. }, _) => unreachable!("it has these parts"),
                (CodeOf::Function { .. }, _) => Shape::Hidden(Hidden::Item, String::new()),
            },
            Ty::Assoc(of) => {
                let of_trait = Ty::Assoc(of.clone());
                let text = self.impls.text(&of_trait);
                // The trait has its arguments in the text; the type in front is made here, since it can have own names
                let of_trait = match Shape::read(&text) {
                    Some(Shape::Assoc(_, of_trait, _)) => of_trait,
                    _ => return Shape::Hole,
                };
                Shape::Assoc(boxed(&of.subject), of_trait, of.name.clone())
            }
        }
    }
}

/// What is written, for counting.
fn kind_of(code: &Code, report: &BodyReport<'_>, id: ExprId) -> &'static str {
    match &code[id] {
        Expr::Path(path) if report.locals.iter().any(|(own, _)| own == path) => LOCAL,
        Expr::Path(_) => "path",
        Expr::Literal(_) => "literal",
        Expr::Block(BlockKind::Async { .. }, _) => "async block",
        Expr::Block(..) => "block",
        Expr::If { .. } => "if",
        Expr::Let { .. } => "let in a condition",
        Expr::Loop { .. } | Expr::While { .. } | Expr::For(_) => "loop",
        Expr::Match { .. } => "match",
        Expr::Call(_) => "call",
        Expr::MethodCall(_) => "x.name()",
        Expr::Operator(id) => match code[*id].kind {
            OperatorKind::Deref => "*x",
            OperatorKind::Index => "x[i]",
            OperatorKind::Try => "x?",
            OperatorKind::Await => "x.await",
            OperatorKind::Equal(_) | OperatorKind::Order(_) => "comparison",
            OperatorKind::MathAssign(_) => "x += y",
            OperatorKind::Not | OperatorKind::Neg | OperatorKind::Math(_) => "x + y",
        },
        Expr::Lazy(..) => "&& and ||",
        Expr::Struct { .. } => "struct literal",
        Expr::Field { .. } => "x.field",
        Expr::Assign { .. } => "x = y",
        Expr::Ref { .. } => "&x",
        Expr::Cast { .. } => "x as T",
        Expr::Closure(_) => "closure",
        Expr::Tuple(_) => "tuple",
        Expr::Array(_) | Expr::Repeat { .. } => "array",
        Expr::Range { .. } => "range",
        Expr::Return(_) | Expr::Break { .. } | Expr::Continue { .. } | Expr::Yield(_) => "return",
        Expr::Macro(_) => "macro call",
        Expr::Underscore | Expr::Unread => "not read",
    }
}

/// What the type of an expression follows from, as far as the holes in it are other ones.
fn sources(code: &Code, id: ExprId) -> Vec<ExprId> {
    match &code[id] {
        Expr::MethodCall(id) => vec![code[*id].of],
        Expr::Field { of, .. } => vec![*of],
        Expr::Operator(id) => [Some(code[*id].of), code[*id].other]
            .into_iter()
            .flatten()
            .collect(),
        Expr::Call(id) => {
            let call = &code[*id];
            call.args.iter().copied().chain([call.callee]).collect()
        }
        _ => Vec::new(),
    }
}

/// Whether the code is in a file that no build of the package has.
fn is_off(report: &BodyReport<'_>) -> bool {
    report.uses.iter().any(|own| match &own.leads {
        Answer::All(_) => false,
        Answer::AtLeast(some) => some
            .gaps()
            .iter()
            .any(|gap| matches!(gap, BodyCause::Name(Cause::SwitchedOff { .. }))),
    })
}

/// `calls` are the places of macro calls. What a macro makes stands there, and is not compared.
pub fn add(
    all: &mut AllSaid,
    report: &BodyReport<'_>,
    names: &Names<'_, '_>,
    calls: &HashSet<BodyPlace>,
    mut place_of: impl FnMut(BodyPlace) -> Option<Place>,
) {
    all.bodies += 1;
    let body = all.bodies;
    let code = report.code;
    if let Some(fault) = report.types.fault() {
        let first = code.exprs.iter().next();
        let place = first.and_then(|(id, _)| place_of(code.whole(id)));
        let (file, place) = place.unwrap_or_default();
        let faults = match is_off(report) {
            true => &mut all.faults_off,
            false => &mut all.faults,
        };
        faults.push(format!("{file}:{place}\t{fault}"));
    }
    let said = |kind, answer: Answer<Ty, &TypeGap>, is_first| {
        let (ty, gaps) = match &answer {
            Answer::All(ty) => (ty, &[][..]),
            Answer::AtLeast(more) => (&more.found, more.gaps()),
        };
        let doubt = gaps.iter().find_map(|gap| match gap {
            TypeGap::Doubt(why) => Some(why.clone()),
            _ => None,
        });
        let gaps = gaps.iter();
        Said {
            kind,
            ty: names.shape(ty),
            gaps: gaps
                .map(|gap| (gap.label(), (body, std::ptr::from_ref(*gap) as usize)))
                .collect(),
            doubt,
            rules: String::new(),
            is_first,
            derefs: Runs::default(),
            operator: None,
            erased: None,
        }
    };
    let erased = report.types.erased().map(|(place, types)| {
        let types = types.ok();
        let types = types.map(|own| (names.shape(&own.from), names.shape(&own.to)));
        (place, types)
    });
    let erased: HashMap<_, _> = erased.collect();
    let mut runs = HashMap::new();
    for one in &report.uses {
        if matches!(one.kind, UseKind::Operator | UseKind::Deref) {
            runs.insert((one.place, one.kind), Runs::of(one, &names.methods));
        }
    }
    // rustc has no expressions in patterns
    let in_patterns = code.pats.iter().flat_map(|(_, pat)| match pat {
        Pat::Value(value) => [Some(*value), None],
        Pat::Range { start, end, .. } => [*start, *end],
        _ => [None, None],
    });
    let in_patterns: HashSet<_> = in_patterns.flatten().collect();
    for (id, _) in code.exprs.iter() {
        let place = code.whole(id);
        if calls.contains(&place) || in_patterns.contains(&id) {
            continue;
        }
        if let Some(place) = place_of(place) {
            let is_known = |id: &ExprId| match report.types.expr(code, *id) {
                Answer::All(_) => true,
                Answer::AtLeast(more) => {
                    more.gaps().iter().all(|gap| matches!(gap, TypeGap::Callee))
                }
            };
            let is_first = sources(code, id).iter().all(is_known);
            let mut said = said(
                kind_of(code, report, id),
                report.types.expr(code, id),
                is_first,
            );
            let sign = code.sign(id);
            said.erased = match &code[id] {
                Expr::Macro(_) => None,
                _ => erased.get(&sign).cloned(),
            };
            said.derefs = match &code[id] {
                // What is added there is inside of it.
                Expr::Macro(_) => Runs::default(),
                _ => runs
                    .get(&(sign, UseKind::Deref))
                    .cloned()
                    .unwrap_or_default(),
            };
            if let Expr::Operator(own) = &code[id]
                && !matches!(code[*own].kind, OperatorKind::Try | OperatorKind::Await)
            {
                said.operator = runs.get(&(sign, UseKind::Operator)).cloned();
            }
            let rules = report.types.rules(code, id).list();
            said.rules = rules.map(|rule| format!(" [{}]", rule.label())).collect();
            all.exprs.insert(place, said);
        }
    }
    for (id, pat) in code.pats.iter() {
        let Pat::Bind { local, .. } = pat else {
            continue;
        };
        let place = code.place_of(id);
        if calls.contains(&place) {
            continue;
        }
        let kind = match code[*local].from {
            Origin::Param => PARAM,
            _ => NAME,
        };
        if let Some(place) = place_of(place) {
            all.names
                .insert(place, said(kind, report.types.local(code, *local), true));
        }
    }
}

/// Something that ploke does not know.
#[derive(Debug, Clone)]
pub struct Hole {
    /// Whether it is a name whose value is known elsewhere, then the end of the place. The first one is where it starts.
    pub order: (bool, String, Vec<usize>),
    /// What is written there.
    pub kind: &'static str,
    pub cause: &'static str,
    pub doubt: Option<String>,
    /// Nothing unknown comes before it.
    pub is_first: bool,
    /// How many expressions and names have it.
    pub count: usize,
}

impl Hole {
    pub fn join(&mut self, other: Self) {
        let count = self.count + other.count;
        if other.order < self.order {
            *self = other;
        }
        self.count = count;
    }
}

#[derive(Debug, Default)]
pub struct Difference {
    pub same: usize,
    /// What is known is right, but it has holes: by the first cause.
    pub partly: usize,
    /// Nothing is known.
    pub unknown: usize,
    /// The function in `glow()`, for which ploke has the target and says no type.
    pub callees: usize,
    /// A type of another package under another name.
    pub other_name: Vec<(Place, String, String)>,
    pub wrong: Vec<(Place, String, String)>,
    /// ploke has an expression and rustc none, and what is written there.
    pub unseen: Vec<(Place, &'static str)>,
    /// And the other way round.
    pub missed: Vec<(Place, String)>,
    /// The holes by number.
    pub holes: HashMap<HoleId, Hole>,
    /// Expressions with a hole, by what is written.
    pub open: BTreeMap<&'static str, usize>,
    pub known: BTreeMap<&'static str, usize>,
    /// How often the compiler does each step, and how often with a value whose type ploke knows. ploke says only those that
    /// are calls.
    pub steps: BTreeMap<Step, (usize, usize)>,
    /// How often something runs without being written, or can: each `*` that is added, and each operator.
    pub runs: BTreeMap<(&'static str, Judged), usize>,
    /// What rustc calls there, and what ploke says.
    pub wrong_runs: Vec<(Place, String, String)>,
}

pub fn compare(
    rustc: &BTreeMap<Place, Typed>,
    left_out: &Types,
    ploke: &BTreeMap<Place, Said>,
) -> Difference {
    let mut found = Difference::default();
    // `&self` and `mut x` start at the name for ploke
    let ends = rustc
        .keys()
        .map(|place| ((&place.0, end_of(&place.1)), place));
    let ends = ends.into_group_map();
    let mut seen = HashSet::new();
    let mut known = HashSet::new();
    for (place, said) in ploke {
        if left_out.several.contains(place) {
            continue;
        }
        let place = match &ends.get(&(&place.0, end_of(&place.1))).map(Vec::as_slice) {
            Some([only]) if [NAME, PARAM].contains(&said.kind) && !rustc.contains_key(place) => {
                only
            }
            _ => place,
        };
        seen.insert(place);
        let Some(typed) = rustc.get(place) else {
            found.unseen.push((place.clone(), said.kind));
            continue;
        };
        let line = |found: &Typed| {
            let after = found.after.as_ref().map(|after| format!(" (then {after})"));
            (
                place.clone(),
                format!("{}{}", found.ty, after.unwrap_or_default()),
                format!("{}{}", said.ty, said.rules),
            )
        };
        let derefs = typed.steps.iter().filter_map(|step| match step {
            Step::CallsDeref => Some("deref"),
            Step::CallsDerefMut => Some("deref_mut"),
            _ => None,
        });
        let asked = [
            ("added *", derefs.collect_vec(), Some(&said.derefs)),
            (
                "operator",
                typed.runs.as_deref().into_iter().collect_vec(),
                said.operator.as_ref(),
            ),
        ];
        for (what, wanted, own) in asked {
            let Some(own) = own else { continue };
            if wanted.is_empty() && *own == Runs::default() {
                continue;
            }
            let judged = own.judge(&wanted, what == "added *");
            *found.runs.entry((what, judged)).or_default() += 1;
            if judged == Judged::Wrong {
                let texts = (wanted.join(", "), own.names.join(", "));
                found.wrong_runs.push((place.clone(), texts.0, texts.1));
            }
        }
        if let Some(judged) = judge_erased(typed, said) {
            *found.runs.entry(("forgotten type", judged)).or_default() += 1;
            if judged == Judged::Wrong {
                let own = match &said.erased {
                    Some(Some((from, to))) => format!("{from} => {to}"),
                    _ => "nothing forgotten".to_string(),
                };
                found.wrong_runs.push((place.clone(), line(typed).1, own));
            }
        }
        if said
            .gaps
            .first()
            .is_some_and(|gap| gap.0 == TypeGap::Callee.label())
            && matches!(typed.ty, Shape::Hidden(Hidden::Item, _))
        {
            found.callees += 1;
            continue;
        }
        let fit = typed.ty.fit(&said.ty);
        match fit {
            Fit::Wrong => found.wrong.push(line(typed)),
            Fit::OtherName => found.other_name.push(line(typed)),
            Fit::Same if said.gaps.is_empty() => found.same += 1,
            _ if said.ty == Shape::Hole => found.unknown += 1,
            Fit::Same | Fit::Partly => found.partly += 1,
        }
        let of_kind = match fit {
            Fit::Same if said.gaps.is_empty() => &mut found.known,
            Fit::Same | Fit::Partly => &mut found.open,
            Fit::OtherName | Fit::Wrong => continue,
        };
        *of_kind.entry(said.kind).or_default() += 1;
        if fit == Fit::Same && said.gaps.is_empty() {
            known.insert(place);
        }
        for (cause, number) in &said.gaps {
            let hole = Hole {
                order: order_of(said.kind, place),
                kind: said.kind,
                cause,
                doubt: said.doubt.clone(),
                is_first: said.is_first,
                count: 1,
            };
            match found.holes.entry(*number) {
                Entry::Occupied(mut own) => own.get_mut().join(hole),
                Entry::Vacant(own) => {
                    own.insert(hole);
                }
            }
        }
    }
    for (place, typed) in rustc {
        if !seen.contains(place) {
            found.missed.push((place.clone(), typed.ty.to_string()));
        }
        for step in &typed.steps {
            let counts = found.steps.entry(*step).or_default();
            counts.0 += 1;
            counts.1 += usize::from(known.contains(place));
        }
    }
    found
}

fn end_of(place: &str) -> &str {
    place.split_once('-').map_or(place, |(_, end)| end)
}

fn order_of(kind: &str, place: &Place) -> (bool, String, Vec<usize>) {
    let (start, end) = place.1.split_once('-').unwrap_or((&place.1, ""));
    let numbers = |text: &str| {
        text.split(':')
            .filter_map(|part| part.parse().ok())
            .collect_vec()
    };
    let mut order = numbers(end);
    // Of those with one end the inner one starts last
    order.extend(
        numbers(start)
            .into_iter()
            .map(|number: usize| usize::MAX - number),
    );
    ([NAME, LOCAL].contains(&kind), place.0.clone(), order)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(columns: &str) -> Place {
        ("src/lib.rs".to_string(), columns.to_string())
    }

    fn typed(ty: &str) -> Typed {
        Typed {
            ty: Shape::read(ty).unwrap(),
            steps: vec![Step::Reference],
            after: None,
            runs: None,
        }
    }

    fn said(kind: &'static str, ty: &str, gaps: &[(&'static str, HoleId)]) -> Said {
        Said {
            kind,
            ty: Shape::read(ty).unwrap(),
            gaps: gaps.to_vec(),
            doubt: None,
            rules: String::new(),
            is_first: true,
            derefs: Runs::default(),
            operator: None,
            erased: None,
        }
    }

    #[test]
    fn a_forgotten_type_is_judged() {
        let conversion = |from: &str, steps: &[Step], to: &str| Typed {
            steps: steps.to_vec(),
            after: Some(Shape::read(to).unwrap()),
            ..typed(from)
        };
        let judge = |typed: &Typed, erased: Option<Option<(&str, &str)>>| {
            let read = |text| Shape::read(text).unwrap();
            let mut own = said("call", "u8", &[]);
            own.erased = erased.map(|own| own.map(|(from, to)| (read(from), read(to))));
            judge_erased(typed, &own)
        };
        let boxed = conversion("Box<Lamp>", &[Step::Unsize], "Box<dyn Shape>");
        let pair = Some(Some(("Lamp", "dyn Shape")));
        assert_eq!(judge(&boxed, pair), Some(Judged::Same));
        assert_eq!(judge(&boxed, None), Some(Judged::Wrong));
        assert_eq!(judge(&boxed, Some(None)), Some(Judged::Open));
        let other = Some(Some(("Bell", "dyn Shape")));
        assert_eq!(judge(&boxed, other), Some(Judged::Wrong));
        let again = [Step::Deref, Step::Reference, Step::Unsize];
        let longer = conversion("&dyn Shape", &again, "&dyn Shape");
        assert_eq!(judge(&longer, None), None);
        assert_eq!(
            judge(&conversion("&Lamp", &again, "&dyn Shape"), other),
            Some(Judged::Wrong)
        );
        let slice = conversion("&[u8; 2]", &[Step::Unsize], "&[u8]");
        assert_eq!(judge(&slice, None), None);
        assert_eq!(judge(&slice, pair), Some(Judged::Wrong));
    }

    #[test]
    fn each_type_is_judged() {
        let rustc = [
            ("1:1-1:2", "u8"),
            ("2:1-2:2", "u8"),
            ("3:1-3:2", "std::vec::Vec<u8, std::alloc::Global>"),
            ("4:1-4:2", "u8"),
            // `mut x`
            ("5:1-5:6", "u8"),
            ("6:1-6:2", "u8"),
        ];
        let rustc = rustc.map(|(at, ty)| (place(at), typed(ty)));
        let hole = ("type from later code", (1, 7));
        let ploke = [
            ("1:1-1:2", said("literal", "u8", &[])),
            ("2:1-2:2", said("literal", "u16", &[])),
            ("3:1-3:2", said("call", "alloc::vec::Vec<_>", &[hole])),
            ("4:1-4:2", said(LOCAL, "_", &[hole])),
            ("5:5-5:6", said(NAME, "u8", &[])),
            ("7:1-7:2", said("literal", "u8", &[])),
        ];
        let ploke = ploke.map(|(at, said)| (place(at), said));
        let found = compare(&rustc.into(), &Types::default(), &ploke.into());
        assert_eq!((found.same, found.partly, found.unknown), (2, 1, 1));
        let wrong = (place("2:1-2:2"), "u8".to_string(), "u16".to_string());
        assert_eq!(found.wrong, [wrong]);
        assert_eq!(found.missed, [(place("6:1-6:2"), "u8".to_string())]);
        assert_eq!(found.unseen, [(place("7:1-7:2"), "literal")]);
        assert_eq!(found.steps[&Step::Reference], (6, 2));
        // The hole of the call is the one of the name
        let holes = found.holes.values().map(|hole| (hole.kind, hole.count));
        assert_eq!(holes.collect_vec(), [("call", 2)]);
    }
}
