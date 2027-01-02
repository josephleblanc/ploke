//! `--causes`: of each `x.name()` that is open, where the type that it waits for was born, and why nobody knows it.
//!
//! "The receiver has no type" is a symptom. A type that is not known is an unknown of the inference, with a number, and that
//! number is in each expression and each local name whose type has it. The innermost place in the text where the number appears
//! is where it was born. If that is what a call, an operator or a field gives, then what that needs says why: the receiver,
//! the arguments and the operands are followed back the same way, through local names to their binding, until a place where
//! nothing that is needed is unknown: a macro call that is not expanded, a parameter, the item of a `for`, a call whose method
//! is in doubt. Why it is not known there is the gap of the unknown: the place that could have decided it, and could not.
//!
//! The gain is not counted, since the cause would have to be removed and every body read again. What is counted is how many
//! calls have a cause as their only one, which is at least as many as the gain. A call with several causes counts in each.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::iter::once;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use itertools::Itertools as _;
use ploke_core::Answer;
use syn_parser::parser::bodies::{BodyOwnerId, BodyPlace, UseKind};
use syn_parser::parser::code::{
    Code, Expanded, Expr, ExprId, Literal, LocalId, NotExpanded, OperatorKind, Origin, Pat, PathId,
};
use syn_parser::parser::graph::{GraphAccess, ParsedCodeGraph};
use syn_parser::parser::nodes::{AnyNodeId, AsAnyNodeId, ModuleNodeId};
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::resolve::module_tree::ModuleTree;
use syn_parser::resolve::type_resolution_v2::bodies::{
    BodyCause, BodyReport, CodeTypes, CodeUse, TypeGap,
};

/// The examples that each cause names.
const EXAMPLES: usize = 3;
/// How much of what is said about a cause is printed.
const SAID: usize = 160;

/// Where a type that is not known was born.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Born {
    /// A parameter of the function or method, or of a closure.
    Param {
        closure: bool,
    },
    /// A macro call that is not expanded.
    Macro {
        path: String,
        why: NotExpanded,
    },
    /// `a::b(..)`, also `Lamp(..)`.
    Call(String),
    /// `x.b(..)`.
    Method(String),
    Operator(OperatorKind),
    /// `x.f`, also `x.0`.
    Field,
    /// `1` or `1.0`, without a suffix.
    Number,
    /// A closure: what it takes, or what it gives.
    Closure,
    /// The value of a block, an `if`, a `match` or a loop.
    Value(&'static str),
    /// A path that names an item: a constant or a static.
    Item(String),
    /// The item of a `for`, which is `<It as IntoIterator>::Item`.
    ItemOfFor,
    /// A struct literal, a tuple, a reference, and the rest.
    Other(&'static str),
}

impl Born {
    /// The kind, for counting.
    fn kind(&self) -> &'static str {
        match self {
            Self::Param { closure: false } => "a parameter",
            Self::Param { closure: true } => "a parameter of a closure",
            Self::Macro { .. } => "a macro call",
            Self::Call(_) => "a call",
            Self::Method(_) => "a method call",
            Self::Operator(OperatorKind::Index) => "`x[i]`",
            Self::Operator(OperatorKind::Deref) => "`*x`",
            Self::Operator(OperatorKind::Try) => "`x?`",
            Self::Operator(OperatorKind::Await) => "`.await`",
            Self::Operator(OperatorKind::Math(_) | OperatorKind::MathAssign(_)) => {
                "an operator on numbers"
            }
            Self::Operator(OperatorKind::Equal(_)) => "`==`",
            Self::Operator(OperatorKind::Order(_)) => "`<`",
            Self::Operator(OperatorKind::Not | OperatorKind::Neg) => "`!` or `-`",
            Self::Field => "a field",
            Self::Number => "a number",
            Self::Closure => "a closure",
            Self::Value(kind) => kind,
            Self::Item(_) => "an item by its path",
            Self::ItemOfFor => "the item of a `for`",
            Self::Other(kind) => kind,
        }
    }

    /// What is written there, if that names something.
    fn detail(&self) -> String {
        match self {
            Self::Macro { path, why } => format!("{path}!, {why:?}"),
            Self::Call(path) | Self::Method(path) | Self::Item(path) => path.clone(),
            _ => String::new(),
        }
    }

    fn said(&self) -> String {
        match self.detail() {
            detail if detail.is_empty() => self.kind().to_string(),
            detail => format!("{} `{detail}`", self.kind()),
        }
    }
}

/// Why a use is open, and where that comes from.
#[derive(Debug)]
struct Root {
    /// The kind of cause, for counting.
    why: String,
    /// What is said about it, in full.
    said: String,
    born: Born,
    /// Where it was born.
    place: BodyPlace,
}

impl Root {
    fn key(&self) -> String {
        format!("{} | born in {}", self.why, self.born.kind())
    }
}

/// The causes of all the uses that were added, by kind.
#[derive(Default)]
pub(super) struct Causes {
    uses: usize,
    groups: BTreeMap<String, Group>,
    /// Each use with its causes, for a look by hand.
    list: Vec<String>,
}

#[derive(Default)]
struct Group {
    calls: usize,
    functions: BTreeSet<String>,
    /// How many uses have this cause and no other.
    only: usize,
    examples: Vec<String>,
}

impl Causes {
    /// `what` says where the use is and what it is, `waits` what is not known there, and `born` of each root where the type
    /// was born. A use counts once for each cause, whatever the number of its roots of that cause.
    fn count(&mut self, owner: &str, what: &str, waits: &str, roots: &[Root], born: &[String]) {
        self.uses += 1;
        let keys: BTreeSet<String> = roots.iter().map(Root::key).collect();
        let only = keys.len() == 1;
        let causes = roots
            .iter()
            .zip(born)
            .map(|(root, born)| format!("{born}: {} ({})", root.said, root.key()))
            .collect::<Vec<_>>();
        self.list
            .push(format!("{owner}\t{what}\t{waits}\t{}", causes.join("\t")));
        for key in keys {
            let group = self.groups.entry(key.clone()).or_default();
            group.calls += 1;
            group.functions.insert(owner.to_string());
            group.only += usize::from(only);
            if group.examples.len() < EXAMPLES
                && let Some((root, born)) =
                    roots.iter().zip(born).find(|(root, _)| root.key() == key)
            {
                group.examples.push(format!(
                    "{owner}: {what}; waits for {waits}; {born}; {}",
                    root.said
                ));
            }
        }
    }

    /// Counts the open `x.name()` of one body.
    fn calls(&mut self, owner: &str, open: &Open<'_>, files: &mut Files<'_>) {
        let id = open.owner;
        for (call, one) in open.uses() {
            let roots = open.roots(call, one);
            let at = files.point(id, one.place);
            let what = format!("`.{}` at {at}, on {}", open.name(call), open.receiver(call));
            let waits = open.waits(one);
            self.one(owner, id, files, &roots, &what, &waits);
        }
    }

    /// Counts the conversions whose type is not known, and the calls of a value whose code is not known.
    fn erased(&mut self, owner: &str, open: &Open<'_>, files: &mut Files<'_>) {
        let id = open.owner;
        let erased = open
            .types
            .erased()
            .filter_map(|(place, found)| found.err().map(|gap| (place, gap)));
        let calls = open
            .types
            .value_calls()
            .filter_map(|(place, found)| found.err().map(|gap| (place, gap)));
        let both = erased
            .map(|own| (own, "a conversion"))
            .chain(calls.map(|own| (own, "a call of a value")));
        for ((place, gap), kind) in both {
            let roots = open.at(place, gap);
            let at = files.point(id, place);
            let what = format!("{kind} at {at}, of {}", open.type_at(place));
            let waits = why(gap);
            self.one(owner, id, files, &roots, &what, &waits);
        }
    }

    /// Says of each root where it was born, and counts the use.
    fn one(
        &mut self,
        owner: &str,
        id: BodyOwnerId,
        files: &mut Files<'_>,
        roots: &[Root],
        what: &str,
        waits: &str,
    ) {
        let born: Vec<String> = roots
            .iter()
            .map(|root| {
                let born = files.point(id, root.place);
                format!("born in {} at {born}", root.born.said())
            })
            .collect();
        self.count(owner, what, waits, roots, &born);
    }

    pub(super) fn print(&self, name: &str) {
        println!("\n{name}: {}", self.uses);
        println!("  calls  functions  alone  cause: why it is not known | where the type was born");
        let sorted = self.groups.iter().sorted_by_key(|(key, group)| {
            (
                usize::MAX - group.calls,
                usize::MAX - group.only,
                (*key).clone(),
            )
        });
        for (key, group) in sorted {
            println!(
                "  {:>6}  {:>9}  {:>5}  {key}",
                group.calls,
                group.functions.len(),
                group.only
            );
            for example in &group.examples {
                println!("          {example}");
            }
        }
        println!("\neach use with its causes, where it is and where the type was born:");
        let mut list = self.list.clone();
        list.sort();
        list.iter().for_each(|line| println!("{line}"));
    }
}

/// Where the causes are counted for one package, with the files of its code.
pub(super) struct Told<'a> {
    causes: &'a mut Causes,
    erased: &'a mut Causes,
    files: Files<'a>,
}

/// The file of each owner of one target, and the lines of each file.
pub(super) struct Files<'a> {
    root: PathBuf,
    graph: &'a ParsedCodeGraph,
    parents: HashMap<AnyNodeId, ModuleNodeId>,
    trees: &'a [ModuleTree],
    lines: HashMap<PathBuf, Arc<Vec<usize>>>,
}

impl<'a> Told<'a> {
    pub(super) fn new(
        root: &Path,
        graph: &'a ParsedCodeGraph,
        trees: &'a [ModuleTree],
        causes: &'a mut Causes,
        erased: &'a mut Causes,
    ) -> Self {
        Self {
            causes,
            erased,
            files: Files::new(root, graph, trees),
        }
    }

    pub(super) fn add(&mut self, package: &str, body: &BodyReport<'_>) {
        let open = Open::of(body);
        let owner = format!("{package}: {}", self.files.name(body.owner));
        self.causes.calls(&owner, &open, &mut self.files);
        self.erased.erased(&owner, &open, &mut self.files);
    }
}

impl<'a> Files<'a> {
    fn new(root: &Path, graph: &'a ParsedCodeGraph, trees: &'a [ModuleTree]) -> Self {
        let relations = trees.iter().flat_map(|tree| tree.tree_relations());
        let contains = relations
            .map(|link| link.rel())
            .filter_map(|relation| match relation {
                SyntacticRelation::Contains { source, target } => Some((target.as_any(), *source)),
                _ => None,
            });
        Self {
            root: root.to_path_buf(),
            graph,
            parents: contains.collect(),
            trees,
            lines: HashMap::new(),
        }
    }

    /// The kind and the name of the owner.
    fn name(&self, owner: BodyOwnerId) -> String {
        let kind = match owner {
            BodyOwnerId::Function(_) => "fn",
            BodyOwnerId::Method(_) => "method",
            BodyOwnerId::Const(_) | BodyOwnerId::AssocConst(_) => "const",
            BodyOwnerId::Static(_) => "static",
            BodyOwnerId::Macro(_) => "macro",
        };
        let name = self
            .graph
            .find_node_unique(owner.into())
            .map(|node| node.name())
            .unwrap_or("?");
        format!("{kind} {name}")
    }

    /// The file and the line of a place in the code of `owner`, from the root of the workspace. The bytes in the owner, if
    /// the file is not found.
    fn point(&mut self, owner: BodyOwnerId, place: BodyPlace) -> String {
        let Some((file, byte)) = self.place_in_file(owner, place) else {
            return format!("byte {} of the owner", place.start);
        };
        let starts = self
            .lines
            .entry(file.clone())
            .or_insert_with(|| Arc::new(line_starts(&file)));
        let line = starts.partition_point(|start| *start <= byte);
        let file = file.strip_prefix(&self.root).unwrap_or(&file);
        format!("{}:{line}", file.display())
    }

    fn place_in_file(&self, owner: BodyOwnerId, place: BodyPlace) -> Option<(PathBuf, usize)> {
        let id: AnyNodeId = owner.into();
        let node = self.graph.find_node_unique(id).ok()?;
        let span = match owner {
            BodyOwnerId::Function(_) => node.as_function().map(|own| own.span),
            BodyOwnerId::Method(_) => node.as_method().map(|own| own.span),
            BodyOwnerId::Const(_) => node.as_const().map(|own| own.span),
            BodyOwnerId::AssocConst(_) => node.as_assoc_const().map(|own| own.span),
            BodyOwnerId::Static(_) => node.as_static().map(|own| own.span),
            BodyOwnerId::Macro(_) => node.as_macro().map(|own| own.span),
        }?;
        let byte = span.written()?.start + place.start as usize;
        self.file_of(id).map(|file| (file, byte))
    }

    /// The file of the module that has `id`, also through modules in the file of another one.
    fn file_of(&self, id: AnyNodeId) -> Option<PathBuf> {
        let mut module = *self.parents.get(&id)?;
        loop {
            let mut nodes = self
                .trees
                .iter()
                .filter_map(|tree| tree.modules().get(&module));
            let file = nodes.find_map(|node| node.file_path());
            if file.is_some() {
                return file.cloned();
            }
            module = *self.parents.get(&module.as_any())?;
        }
    }
}

fn line_starts(file: &Path) -> Vec<usize> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    [0].into_iter()
        .chain(text.match_indices('\n').map(|(at, _)| at + 1))
        .collect()
}

/// The code of one owner, with where each unknown of it was born.
struct Open<'c> {
    owner: BodyOwnerId,
    code: &'c Code,
    types: &'c CodeTypes,
    open: Vec<(ExprId, &'c CodeUse<'c>)>,
    /// The expression at the place of its sign.
    signs: HashMap<BodyPlace, ExprId>,
    /// The local name of each path.
    locals: HashMap<PathId, LocalId>,
    /// Where each local name is bound, and where its value comes from.
    bindings: HashMap<LocalId, (BodyPlace, Origin)>,
    /// The whole place of each closure, to tell its parameters from those of the function.
    closures: Vec<BodyPlace>,
    /// The callee of each `f(..)`. Its type is what the call gives: the call is the place, not the path.
    callees: HashSet<ExprId>,
    /// Each place where an unknown appears, found when it is asked for the first time.
    seen: OnceCell<HashMap<u32, Vec<Spot<'c>>>>,
}

/// Following the unknowns of one use back.
#[derive(Default)]
struct Walk {
    seen: HashSet<u32>,
    roots: Vec<Root>,
}

impl<'c> Open<'c> {
    fn of(body: &'c BodyReport<'c>) -> Self {
        let code = body.code;
        let signs: HashMap<BodyPlace, ExprId> = code
            .exprs
            .iter()
            .map(|(id, _)| (code.sign(id), id))
            .collect();
        // The signs of all `x.name()`: another expression can have the same place, as in what a macro made.
        let methods: HashMap<BodyPlace, ExprId> = code
            .exprs
            .iter()
            .filter(|(_, expr)| matches!(expr, Expr::MethodCall(_)))
            .map(|(id, _)| (code.sign(id), id))
            .collect();
        let is_open = |one: &&CodeUse<'c>| {
            one.kind == UseKind::MethodCall && matches!(one.leads, Answer::AtLeast(_))
        };
        let open = body
            .uses
            .iter()
            .filter(is_open)
            .filter_map(|one| methods.get(&one.place).map(|id| (*id, one)))
            .collect();
        let locals = body.locals.iter().copied().collect();
        let mut bindings = HashMap::new();
        for (pat, own) in code.pats.iter() {
            if let Pat::Bind { local, .. } = own {
                bindings.insert(*local, (code.place_of(pat), code[*local].from));
            }
        }
        let closures = code
            .exprs
            .iter()
            .filter(|(_, expr)| matches!(expr, Expr::Closure(_)))
            .map(|(id, _)| code.whole(id))
            .collect();
        let callees = code
            .exprs
            .iter()
            .filter_map(|(_, expr)| match expr {
                Expr::Call(at) => Some(code[*at].callee),
                _ => None,
            })
            .collect();
        Self {
            owner: body.owner,
            code,
            types: &body.types,
            open,
            signs,
            locals,
            bindings,
            closures,
            callees,
            seen: OnceCell::new(),
        }
    }

    fn uses(&self) -> impl Iterator<Item = (ExprId, &'c CodeUse<'c>)> {
        self.open.iter().copied()
    }

    fn call(&self, id: ExprId) -> &'c syn_parser::parser::code::MethodCall {
        let Expr::MethodCall(at) = &self.code[id] else {
            unreachable!("only method calls are here, {id:?}");
        };
        &self.code[*at]
    }

    fn name(&self, id: ExprId) -> &'c str {
        self.code.text(self.call(id).name)
    }

    /// The type of the receiver of a call, as far as it is known.
    fn receiver(&self, id: ExprId) -> String {
        self.type_of(self.call(id).of)
    }

    /// The type of the expression at `place`, as far as it is known.
    fn type_at(&self, place: BodyPlace) -> String {
        self.signs
            .get(&place)
            .map_or_else(|| "?".to_string(), |id| self.type_of(*id))
    }

    fn type_of(&self, id: ExprId) -> String {
        let found = match self.types.expr(self.code, id) {
            Answer::All(ty) => ty,
            Answer::AtLeast(more) => more.found,
        };
        cut(&format!("{found:?}"))
    }

    /// What one open call waits for, in short: the kinds of the gaps of its leads.
    fn waits(&self, one: &'c CodeUse<'c>) -> String {
        let Answer::AtLeast(more) = &one.leads else {
            unreachable!("only open calls are here");
        };
        let kinds: BTreeSet<String> = more.gaps().iter().map(why_cause_short).collect();
        kinds.into_iter().collect::<Vec<_>>().join(", ")
    }

    /// The causes of one open call: of each unknown in the type of its receiver, followed back to where a type that it
    /// needs is not known.
    fn roots(&self, id: ExprId, one: &'c CodeUse<'c>) -> Vec<Root> {
        let receiver = self.call(id).of;
        let Answer::AtLeast(more) = &one.leads else {
            unreachable!("only open calls are here");
        };
        let mut walk = Walk::default();
        for cause in more.gaps() {
            let BodyCause::NoType(gap) = cause else {
                // The type is known, and the method is in doubt.
                walk.roots.push(Root {
                    why: why_cause(cause),
                    said: said_cause(cause),
                    born: Born::Method(self.name(id).to_string()),
                    place: one.place,
                });
                continue;
            };
            let unknowns = self.types.unknowns(self.code, receiver);
            // A type whose tree is known, but whose head is not: `T::Item`, or a type of a package that is not read.
            if unknowns.is_empty() {
                walk.roots.push(Root {
                    why: why(gap),
                    said: said(gap),
                    born: self.born_of(receiver),
                    place: self.code.whole(receiver),
                });
            }
            for unknown in unknowns {
                let need = match unknown.number {
                    Some(number) => Need::Unknown(number, unknown.gap),
                    None => Need::Unread(unknown.gap, receiver),
                };
                self.follow(&mut walk, need, None);
            }
        }
        walk.roots
    }

    /// The causes of a conversion at `place` whose type is not known because of `gap`.
    fn at(&self, place: BodyPlace, gap: &TypeGap) -> Vec<Root> {
        let Some(id) = self.signs.get(&place).copied() else {
            return Vec::new();
        };
        let mut walk = Walk::default();
        for unknown in self.types.unknowns(self.code, id) {
            let need = match unknown.number {
                Some(number) => Need::Unknown(number, unknown.gap),
                None => Need::Unread(unknown.gap, id),
            };
            self.follow(&mut walk, need, None);
        }
        if walk.roots.is_empty() {
            // The type that is converted to is the one that is not known, and it is not the type of an expression here.
            walk.roots.push(Root {
                why: why(gap),
                said: said(gap),
                born: self.born_of(id),
                place: self.code.whole(id),
            });
        }
        walk.roots
    }

    /// One thing that an expression needs is not known. Where it was born is a root, if nothing that is needed there is
    /// unknown; else each of those is followed the same way. A number is followed once.
    fn follow(&self, walk: &mut Walk, need: Need<'c>, from: Option<&Spot<'c>>) {
        let (number, gap) = match need {
            Need::Unread(gap, at) => {
                walk.roots.push(Root {
                    why: why(gap),
                    said: said(gap),
                    born: self.born_of_input(at),
                    place: self.code.whole(at),
                });
                return;
            }
            Need::Unknown(number, gap) => (number, gap),
        };
        if !walk.seen.insert(number) {
            return;
        }
        let Some(spot) = self.born(number) else {
            // The number is in no expression of its own, as the output in the type of a callee: the place that needed it is.
            let (place, born) = match from {
                Some(spot) => (spot.sign, spot.born.clone()),
                None => return,
            };
            walk.roots.push(Root {
                why: why(gap),
                said: said(gap),
                born,
                place,
            });
            return;
        };
        let root = Root {
            why: why(spot.gap),
            said: said(spot.gap),
            born: spot.born.clone(),
            place: spot.sign,
        };
        let Some(expr) = spot.expr else {
            walk.roots.push(root);
            return;
        };
        let needs: Vec<Need<'c>> = self
            .needs(expr)
            .into_iter()
            .filter(|need| match need {
                Need::Unknown(own, _) => !walk.seen.contains(own),
                Need::Unread(..) => true,
            })
            .collect();
        if needs.is_empty() {
            walk.roots.push(root);
            return;
        }
        for need in needs {
            self.follow(walk, need, Some(spot));
        }
    }

    /// What the type of `id` is made of: the arguments of a call, the receiver and the arguments of a method call, the
    /// operands of an operator, the expression of a field; and the rest of what it gives. Of `x[i]`, `*x`, `x?` and `.await`
    /// only the receiver: the output is the method's of the receiver. An input whose type is open but has no unknown, as
    /// `other::Vec`, is a need of its own.
    fn needs(&self, id: ExprId) -> Vec<Need<'c>> {
        let code = self.code;
        let only_receiver = matches!(
            code[id],
            Expr::Operator(at) if matches!(code[at].kind, OperatorKind::Index | OperatorKind::Deref | OperatorKind::Try | OperatorKind::Await)
        );
        let inputs: Vec<ExprId> = match code[id] {
            Expr::Call(at) => code[at].args.to_vec(),
            Expr::MethodCall(at) => {
                let call = &code[at];
                once(call.of).chain(call.args.iter().copied()).collect()
            }
            Expr::Operator(at) if only_receiver => vec![code[at].of],
            Expr::Operator(at) => {
                let own = &code[at];
                once(own.of).chain(own.other).collect()
            }
            Expr::Field { of, .. } => vec![of],
            _ => Vec::new(),
        };
        let of_input = inputs.iter().flat_map(|input| self.needs_of(*input));
        let own = self
            .types
            .unknowns(code, id)
            .into_iter()
            .filter_map(|unknown| {
                unknown
                    .number
                    .map(|number| Need::Unknown(number, unknown.gap))
            });
        needs_once(of_input.chain(own).collect())
    }

    /// What `id` needs: its unknowns, or else why its type is open although it has none.
    fn needs_of(&self, id: ExprId) -> Vec<Need<'c>> {
        let unknowns = self.types.unknowns(self.code, id);
        if !unknowns.is_empty() {
            return unknowns
                .iter()
                .filter_map(|unknown| {
                    unknown
                        .number
                        .map(|number| Need::Unknown(number, unknown.gap))
                })
                .collect();
        }
        match self.types.expr(self.code, id) {
            Answer::AtLeast(more) => more
                .gaps()
                .iter()
                .map(|gap| Need::Unread(gap, id))
                .collect(),
            Answer::All(_) => Vec::new(),
        }
    }

    /// Where the type of an input is born: a local name in its binding, the rest where it is written.
    fn born_of_input(&self, id: ExprId) -> Born {
        let Expr::Path(path) = self.code[id] else {
            return self.born_of(id);
        };
        let Some(local) = self.locals.get(&path) else {
            return self.born_of(id);
        };
        let Some((place, origin)) = self.bindings.get(local) else {
            return self.born_of(id);
        };
        self.born_of_local(*place, *origin, |_| false)
            .unwrap_or_else(|| self.born_of(id))
    }

    /// The innermost place where `number` appears, and what is written there. Of two places in each other, such as `&x[0]`
    /// and `x[0]`, the inner one is where the type was born: the other only wraps it. Of places beside each other, the first.
    fn born(&self, number: u32) -> Option<&Spot<'c>> {
        self.seen
            .get_or_init(|| self.where_is())
            .get(&number)?
            .iter()
            .min_by_key(|spot| (spot.whole.end, u32::MAX - spot.whole.start))
    }

    /// Each place where each unknown appears: in an expression whose type has it, and in a local name whose type has it.
    fn where_is(&self) -> HashMap<u32, Vec<Spot<'c>>> {
        let mut found: HashMap<u32, Vec<Spot>> = HashMap::new();
        let mut add = |number: u32, spot: Spot<'c>| {
            found.entry(number).or_default().push(spot);
        };
        let has = |id: ExprId, number: u32| {
            self.types
                .unknowns(self.code, id)
                .iter()
                .any(|own| own.number == Some(number))
        };
        for (id, expr) in self.code.exprs.iter() {
            // A local name is where its type is used, not where the type was born. Its binding is. The callee of a call
            // only names what the call gives.
            if matches!(expr, Expr::Path(path) if self.locals.contains_key(path))
                || self.callees.contains(&id)
            {
                continue;
            }
            for unknown in self.types.unknowns(self.code, id) {
                if let Some(number) = unknown.number {
                    let whole = self.code.whole(id);
                    let sign = self.code.sign(id);
                    add(
                        number,
                        Spot {
                            whole,
                            sign,
                            expr: Some(id),
                            born: self.born_of(id),
                            gap: unknown.gap,
                        },
                    );
                }
            }
        }
        for (id, _) in self.code.locals.iter() {
            // `let x;` says nothing: the assignments do, and they are expressions.
            let Some((place, Origin::Param | Origin::Value(_) | Origin::PartOf(_))) =
                self.bindings.get(&id)
            else {
                continue;
            };
            let place = *place;
            for unknown in self.types.unknowns_of_local(self.code, id) {
                if let Some(number) = unknown.number
                    && let Some(born) =
                        self.born_of_local(place, self.code[id].from, |expr| has(expr, number))
                {
                    add(
                        number,
                        Spot {
                            whole: place,
                            sign: place,
                            expr: None,
                            born,
                            gap: unknown.gap,
                        },
                    );
                }
            }
        }
        found
    }

    /// What is written at `id`, for a type that is not known.
    fn born_of(&self, id: ExprId) -> Born {
        let code = self.code;
        let path = |path: PathId| {
            code[path]
                .names
                .iter()
                .map(|name| code.text(*name))
                .collect::<Vec<_>>()
                .join("::")
        };
        match code[id] {
            Expr::Macro(at) => match code[at].made {
                Expanded::Not(why) => Born::Macro {
                    path: path(code[at].path),
                    why,
                },
                _ => Born::Other("a macro call that is expanded"),
            },
            Expr::Call(call) => {
                let call = &code[call];
                match &code[call.callee] {
                    Expr::Path(at) => Born::Call(path(*at)),
                    _ => Born::Call("(..)(..)".to_string()),
                }
            }
            Expr::MethodCall(at) => Born::Method(code.text(code[at].name).to_string()),
            Expr::Operator(own) => Born::Operator(code[own].kind),
            Expr::Field { .. } => Born::Field,
            Expr::Literal(
                Literal::Int { suffix: None, .. } | Literal::Float { suffix: None, .. },
            ) => Born::Number,
            Expr::Closure(_) => Born::Closure,
            Expr::Block(..) => Born::Value("the value of a block"),
            Expr::If { .. } => Born::Value("the value of an `if`"),
            Expr::Match { .. } => Born::Value("the value of a `match`"),
            Expr::Loop { .. } => Born::Value("the value of a loop"),
            Expr::While { .. } => Born::Value("the value of a `while`"),
            Expr::For(_) => Born::Value("the value of a `for`"),
            Expr::Path(at) => Born::Item(path(at)),
            Expr::Struct { .. } => Born::Other("a struct literal"),
            Expr::Tuple(_) => Born::Other("a tuple"),
            Expr::Array(_) | Expr::Repeat { .. } => Born::Other("an array"),
            Expr::Ref { .. } => Born::Other("a reference"),
            Expr::Cast { .. } => Born::Other("a cast"),
            Expr::Range { .. } => Born::Other("a range"),
            Expr::Assign { .. } => Born::Other("an assignment"),
            Expr::Return(_) | Expr::Break { .. } | Expr::Continue { .. } | Expr::Yield(_) => {
                Born::Other("a jump")
            }
            Expr::Lazy(..) => Born::Other("`&&` or `||`"),
            Expr::Let { .. } => Born::Other("a `let` in a condition"),
            Expr::Literal(_) => Born::Other("a literal"),
            Expr::Underscore => Born::Other("`_`"),
            Expr::Unread => Born::Other("code that is not read"),
        }
    }

    /// What a local name adds to where its unknown was born, if the value that it takes apart does not have the unknown
    /// itself: then that value is where it was born, and it is found as an expression. A parameter is where its own is born.
    fn born_of_local(
        &self,
        place: BodyPlace,
        origin: Origin,
        has: impl Fn(ExprId) -> bool,
    ) -> Option<Born> {
        match origin {
            Origin::Param => {
                let closure = self
                    .closures
                    .iter()
                    .any(|whole| whole.start <= place.start && place.end <= whole.end);
                Some(Born::Param { closure })
            }
            // `x` in `for x in it` is `<It as IntoIterator>::Item`, which `it` need not have in its own type.
            Origin::Value(expr) | Origin::PartOf(expr) if has(expr) => None,
            Origin::Value(_) => Some(Born::Other("a pattern")),
            Origin::PartOf(_) => Some(Born::ItemOfFor),
            Origin::Later => unreachable!("left out above"),
        }
    }
}

/// Where an unknown appears: the whole expression, to find the innermost, and its sign, to name the place. The expression
/// is `None` for the binding of a local name.
#[derive(Debug, Clone)]
struct Spot<'c> {
    whole: BodyPlace,
    sign: BodyPlace,
    expr: Option<ExprId>,
    born: Born,
    gap: &'c TypeGap,
}

/// One thing that an expression needs, and why it is not known.
#[derive(Debug, Clone, Copy)]
enum Need<'c> {
    /// An unknown of its type.
    Unknown(u32, &'c TypeGap),
    /// Its type is open, but has no unknown: the head is not read, as `other::Vec`. The expression is where it is used.
    Unread(&'c TypeGap, ExprId),
}

impl Need<'_> {
    fn same(&self, other: &Need<'_>) -> bool {
        match (self, other) {
            (Need::Unknown(own, _), Need::Unknown(other, _)) => own == other,
            (Need::Unread(_, own), Need::Unread(_, other)) => own == other,
            _ => false,
        }
    }
}

/// The needs, each once.
fn needs_once(needs: Vec<Need<'_>>) -> Vec<Need<'_>> {
    let mut seen: Vec<Need<'_>> = Vec::new();
    for need in needs {
        if !seen.iter().any(|own| own.same(&need)) {
            seen.push(need);
        }
    }
    seen
}

/// The kind of the gap of a lead, for what a use waits for.
fn why_cause_short(cause: &BodyCause) -> String {
    match cause {
        BodyCause::NoType(gap) => why(gap),
        cause => why_cause(cause),
    }
}

/// The kind of a gap, for counting.
fn why(gap: &TypeGap) -> String {
    match gap {
        TypeGap::Doubt(text) => kind_of_doubt(text),
        TypeGap::Name(cause) => format!("name: {}", cause.label()),
        TypeGap::Macro(_) => "a macro call that is not expanded".to_string(),
        gap => gap.label().to_string(),
    }
}

fn said(gap: &TypeGap) -> String {
    match gap {
        TypeGap::Doubt(text) => cut(text),
        TypeGap::Name(cause) => cut(&format!("{cause:?}")),
        gap => gap.label().to_string(),
    }
}

fn why_cause(cause: &BodyCause) -> String {
    match cause {
        BodyCause::Doubt(text) => format!("doubt about the method: {}", kind_of_doubt(text)),
        BodyCause::NoType(_) => unreachable!("the type of the receiver is asked apart"),
        cause => cause.label().to_string(),
    }
}

fn said_cause(cause: &BodyCause) -> String {
    match cause {
        BodyCause::Doubt(text) => format!("doubt about the method: {}", cut(text)),
        cause => cut(&format!("{cause:?}")),
    }
}

/// The kind of a doubt, with the names left out: `methods of rayon::iter::FromParallelIterator` is `methods of a trait`,
/// `macro call Error! in ploke_db` is `macro call`, and `name Vec (other crate)` keeps what is in brackets.
fn kind_of_doubt(text: &str) -> String {
    // An item that is not read is named by its whole text, which is long. The kind is what counts.
    if text.starts_with("item that is not read: ") {
        return "item that is not read".to_string();
    }
    let kind = match text.split_once(" in ") {
        Some((kind, _)) => kind,
        None => text,
    };
    if kind.starts_with("methods of ") {
        return "methods of a trait".to_string();
    }
    if kind.starts_with("macro call ") {
        return "macro call".to_string();
    }
    match kind.strip_prefix("name ") {
        Some(_) => match kind.split_once(" (") {
            Some((_, rest)) => format!("name ({rest}"),
            None => "name".to_string(),
        },
        None => kind.to_string(),
    }
}

fn cut(text: &str) -> String {
    text.chars().take(SAID).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn_parser::KnownPackages;
    use syn_parser::resolve::type_resolution_v2::bodies::resolve_types_and_bodies;

    /// A package whose `other` is not on disk, so nothing of it is known. What is open in it, and why.
    fn open(text: &str) -> Causes {
        let folder = tempfile::tempdir().expect("a folder");
        std::fs::create_dir(folder.path().join("src")).expect("a folder");
        let manifest = "[package]\nname = \"born\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\nother = \"1\"";
        std::fs::write(folder.path().join("Cargo.toml"), manifest).expect("a file");
        std::fs::write(folder.path().join("src/lib.rs"), text).expect("a file");
        let known = KnownPackages::default();
        let output =
            syn_parser::parse_crate_with_packages(folder.path(), &known).expect("a package");
        let graph = output.merged_graph.expect("a graph");
        let trees = output.module_trees;
        let (_, code) = resolve_types_and_bodies(&graph, &trees).expect("the code");
        let (mut open, mut erased) = (Causes::default(), Causes::default());
        let root = folder.path();
        for body in &code.bodies {
            Told::new(root, &graph, &trees, &mut open, &mut erased).add("born", body);
        }
        open
    }

    #[test]
    fn a_type_is_born_where_its_number_first_appears() {
        let open = open(
            "\nfn from_call(x: u8) { let a = other::thing(x); a.len(); }\n\
             fn through_names(x: u8) { let a = other::thing(x); let b = a; let c = b; c.len(); }\n\
             fn through_calls(x: u8) { let a = other::thing(x); let b = other::more(a); let c = b.clone(); c.len(); }\n\
             fn two_roots(x: u8) { let a = (other::thing(x), other::more(x)); a.len(); }\n\
             fn from_macro() { let a = nope!(); a.len(); }\n\
             fn from_index(v: other::Vec) { let i = &v[0]; i.len(); }\n",
        );
        assert_eq!(open.uses, 7, "{:?}", open.groups.keys());
        let group = |part: &str| {
            let found = open
                .groups
                .iter()
                .find(|(key, _)| key.contains(part))
                .unwrap_or_else(|| panic!("no cause has {part}: {:?}", open.groups.keys()));
            found.1
        };
        // Through three names, and through two calls, back to the call whose type is not known, in four functions. The
        // receiver with two such calls counts once.
        let call = group("type of another package | born in a call");
        assert_eq!(call.calls, 5);
        assert_eq!(call.functions.len(), 4);
        let twice = open
            .list
            .iter()
            .filter(|line| line.starts_with("born: fn two_roots"))
            .collect::<Vec<_>>();
        assert_eq!(twice.len(), 1, "{twice:?}");
        assert_eq!(
            twice[0]
                .matches("type of another package | born in a call")
                .count(),
            2
        );
        assert!(
            call.examples
                .iter()
                .any(|line| line.contains("through_calls")
                    && line.contains("born in a call `other::thing`")),
            "{:?}",
            call.examples
        );
        assert!(
            call.examples
                .iter()
                .any(|line| line.contains("through_names")
                    && line.contains("born in a call `other::thing`")),
            "{:?}",
            call.examples
        );
        let call = group("born in a macro call");
        assert_eq!(call.calls, 1);
        assert!(call.examples[0].contains("born in a macro call `nope!, NotFound`"));
        // `&v[0]` wraps `v[0]`: the type is born in `x[i]`, not in the reference.
        let index = group("born in `x[i]`");
        assert_eq!(index.calls, 1);
        assert!(
            index.examples[0].contains("from_index"),
            "{:?}",
            index.examples
        );
    }

    #[test]
    fn the_names_of_a_doubt_are_left_out() {
        assert_eq!(
            kind_of_doubt("methods of rayon::iter::FromParallelIterator"),
            "methods of a trait"
        );
        assert_eq!(
            kind_of_doubt("macro call in ratatui::style::Stylize"),
            "macro call"
        );
        assert_eq!(kind_of_doubt("macro call Error! in ploke_db"), "macro call");
        assert_eq!(
            kind_of_doubt("name Vec (other crate)"),
            "name (other crate)"
        );
        assert_eq!(kind_of_doubt("which type?"), "which type?");
        assert_eq!(
            kind_of_doubt("code of a constant that is not read in cozo"),
            "code of a constant that is not read"
        );
        assert_eq!(
            kind_of_doubt("item that is not read: # [cfg (feature = \"x\")] pub fn go() { .. }"),
            "item that is not read"
        );
    }
}
