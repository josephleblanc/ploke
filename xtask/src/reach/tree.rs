//! What is written in the code of one piece, from its tree. [`Sites`] says where something can run. What runs there by the type of
//! a value is in the graph, so this looks only at what needs no types.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use ploke_core::Answer;
use syn_parser::parser::bodies::BodyPlace;
use syn_parser::parser::code::{
    Code, DOLLAR_CRATE, Expanded, Expr, ExprId, Front, MathOp, NotExpanded, OperatorKind, PathId,
    PathStart,
};
use syn_parser::parser::nodes::AnyNodeId;
use syn_parser::resolve::impls::{CodeOf, Declared, Doubt, Method, Runs, Ty};
use syn_parser::resolve::type_resolution_v2::bodies::BodyReport;
use syn_parser::resolve::type_resolution_v2::bodies::sites::{Around as Inside, SiteKind, Sites};

use super::builds::can_have;
use super::facts::{Reason, Unsafe};
use super::source::{Closure, Found, Seen, Written};
use super::stored::Id;
use super::unsafety::{self, Decided, Outside};

/// What a gap says after the name of a macro call that is [`NotExpanded::BehindUse`].
pub(super) const BEHIND_USE: &str =
    " (a `use` of this name can bring a macro that nobody has read)";

/// The code of one owner, kept until all packages are stored.
pub struct Tree {
    pub(super) code: Arc<Code>,
    pub(super) sites: Sites,
    /// The names of the uses of the sites, by path.
    written: HashMap<PathId, String>,
    taken: BTreeSet<String>,
    /// For each call of a closure of the same code the number of its expression, by the place of `f` in `f()`.
    called: HashMap<BodyPlace, usize>,
    /// By the place of the call, as the graph has it.
    handed: HashMap<(usize, usize), Handed>,
}

/// What a function of `std` can run because of the types that it is called with.
#[derive(Default)]
pub(super) struct Handed {
    pub(super) items: BTreeSet<Id>,
    pub(super) outside: BTreeSet<String>,
    /// The packages that have an impl which runs, and the method.
    pub(super) packages: BTreeSet<String>,
    /// Why there can be more, or what only the caller knows.
    pub(super) open: BTreeSet<String>,
}

impl Handed {
    fn add(&mut self, runs: &Answer<Vec<Method>, Doubt>) {
        let (runs, gaps) = match runs {
            Answer::All(runs) => (runs, &[][..]),
            Answer::AtLeast(part) => (&part.found, part.gaps()),
        };
        for method in runs {
            match (&method.runs, &method.declared) {
                (Runs::One(id), _) => {
                    self.items.insert(id_of((*id).into()));
                }
                (Runs::Outside, Declared::Outside(path)) => {
                    self.outside.insert(path.join("::"));
                }
                (Runs::Package(name), Declared::Outside(path)) => {
                    self.packages
                        .insert(format!("{} in {name}", path.join("::")));
                }
                // Its code was read.
                (Runs::Nothing, _) => {}
                // Whoever makes a closure or names a function is linked to it there.
                (Runs::Code(_), _) => {}
                (Runs::Open(_), Declared::Outside(path)) => {
                    self.open.insert(format!("any {}", path.join("::")));
                }
                (_, declared) => {
                    self.open.insert(format!("any {declared:?}"));
                }
            }
        }
        // Its name is enough: a type in it can be long.
        let gaps = gaps.iter().map(|gap| format!("{gap:?}"));
        let name = |gap: String| gap.split(['(', ' ']).next().map(str::to_string);
        self.open.extend(gaps.filter_map(name));
    }
}

pub(super) fn id_of(id: AnyNodeId) -> Id {
    *id.uuid().as_bytes()
}

impl Tree {
    pub fn new(
        code: Arc<Code>,
        report: &BodyReport,
    ) -> Result<Self, syn_parser::error::SynParserError> {
        let sites = report.sites()?;
        let names = sites.all.iter().filter_map(|site| match site.what {
            SiteKind::Name {
                path,
                number: Some(number),
                ..
            } => Some((path, report.uses[number].path.join("::"))),
            _ => None,
        });
        let called = report.types.value_calls();
        let called = called.filter_map(|(place, call)| match call.ok()?.by {
            Ty::Code(own) if own.id.of == CodeOf::Closure => Some((place, own.id.number as usize)),
            _ => None,
        });
        let mut handed: HashMap<_, Handed> = HashMap::new();
        let mut open: HashMap<(usize, usize), isize> = HashMap::new();
        let key = |place: BodyPlace| (bytes(place).start, bytes(place).end);
        for (place, runs) in report.types.handed() {
            let own = handed.entry(key(*place)).or_default();
            own.add(&runs.runs);
            runs.drops.iter().for_each(|drops| own.add(drops));
            *open.entry(key(*place)).or_default() -= 1;
        }
        // A macro can make several calls at one place, and each has to be known.
        for site in &sites.all {
            let place = match site.what {
                SiteKind::Name { path, .. } => code.place_of(path),
                SiteKind::Method(_) => site.place,
                _ => continue,
            };
            *open.entry(key(place)).or_default() += 1;
        }
        handed.retain(|place, _| open[place] == 0);
        // What an import in this code brings, `use crate::mine as std;` too: the name can be one of a package then.
        let taken = code
            .blocks
            .iter()
            .flat_map(|(_, block)| block.imports.iter())
            .filter_map(|import| import.brings.name())
            .map(|name| code.text(name).to_string())
            .collect();
        Ok(Self {
            handed,
            written: names.collect(),
            called: called.collect(),
            taken,
            code,
            sites,
        })
    }

    /// The names that an import inside this code brings ([`unsafety::is_outside`]).
    fn takes(&self, name: &str) -> bool {
        self.taken.contains(name)
    }

    /// Nothing is known if it is `None`.
    pub(super) fn handed_at(&self, place: &Range<usize>) -> Option<&Handed> {
        self.handed.get(&(place.start, place.end))
    }

    /// As it is written.
    fn name_of(&self, path: PathId) -> String {
        if let Some(name) = self.written.get(&path) {
            return name.clone();
        }
        let own = &self.code[path];
        let names = own.names.iter().map(|name| self.code.text(*name));
        let names = names.collect::<Vec<_>>().join("::");
        match own.start {
            PathStart::Names(Front::Nothing) | PathStart::Type(_) | PathStart::Trait { .. } => {
                names
            }
            PathStart::Names(Front::Colons) => format!("::{names}"),
            PathStart::Names(Front::Crate) => format!("{DOLLAR_CRATE}::{names}"),
        }
    }

    /// The macros whose call stands exactly at `place`, as they are written: what they made is there. A written `unsafe` block
    /// inside the arguments of a macro has a place of its own, inside the call, so it is not one of these. Several can share a
    /// place when the body of one macro calls another.
    fn calls_at(&self, place: BodyPlace) -> impl Iterator<Item = String> + '_ {
        self.code
            .macro_calls
            .iter()
            .filter(move |one| self.code.place_of(one.0) == place)
            .map(|one| self.name_of(self.code[one.0].path))
    }
}

struct Reader<'a> {
    tree: &'a Tree,
    /// Those that some package can have.
    features: &'a HashSet<String>,
    /// The text of the piece, as its places are.
    text: &'a str,
    /// The code is what a derive of the standard library made: its `unsafe` is trusted.
    is_derived: bool,
    /// The names that mean a package that is not ours. A macro that is written with one of them in front made code that is
    /// outside ([`unsafety::is_outside`]).
    outside: &'a Outside,
    written: Written,
}

fn bytes(place: BodyPlace) -> Range<usize> {
    place.start as usize..place.end as usize
}

/// `is_unsafe`: whether it is an `unsafe fn`. `is_derived`: the code is what a derive of the standard library made, whose `unsafe`
/// is trusted as that of `std`. `text`: the text of the piece as it was read, for what stands in an attribute.
pub fn read(
    tree: &Tree,
    is_unsafe: bool,
    is_derived: bool,
    features: &HashSet<String>,
    text: &str,
    outside: &Outside,
) -> Written {
    let code = &*tree.code;
    let mut reader = Reader {
        tree,
        features,
        text,
        is_derived,
        outside,
        written: Written::default(),
    };
    let closures = tree.sites.closures.iter().map(|id| Closure {
        bytes: bytes(code.whole(*id)),
        around: reader.closure_of(tree.sites.exprs[id]),
    });
    reader.written.closures = closures.collect();
    let inside = tree.sites.exprs.iter();
    let (settled, running): (Vec<_>, Vec<_>) = inside.partition(|(_, inside)| inside.is_const);
    let sign = |(id, _): (&ExprId, _)| bytes(code.sign(*id));
    reader.written.consts = settled.into_iter().map(sign).collect();
    for one in running {
        reader.written.consts.remove(&sign(one));
    }
    if is_unsafe {
        let start = BodyPlace { start: 0, end: 0 };
        reader.refuse(Unsafe::Fn, "unsafe fn", start, Inside::default());
    }
    reader.sites();
    reader.written
}

impl Reader<'_> {
    /// Its number.
    fn closure_of(&self, inside: Inside) -> Option<usize> {
        let id = inside.closure?;
        self.tree.sites.closures.iter().position(|one| *one == id)
    }

    fn push(&mut self, seen: Seen, place: BodyPlace, inside: Inside) {
        let closure = self.closure_of(inside);
        self.written.found.push(Found {
            seen,
            bytes: bytes(place),
            closure,
            is_const: inside.is_const,
        });
    }

    fn gap(&mut self, reason: Reason, name: impl Into<String>, place: BodyPlace, inside: Inside) {
        self.push(Seen::Gap(reason, name.into()), place, inside);
    }

    fn refuse(&mut self, kind: Unsafe, name: impl Into<String>, place: BodyPlace, inside: Inside) {
        if !self.is_derived {
            self.push(Seen::Refused(kind, name.into()), place, inside);
        }
    }

    /// An `unsafe` block as the tree has it. It is refused unless macros of other packages alone made it: rustc's lint does not
    /// report what the body of such a macro wrote ([`unsafety::is_outside`]), and here that is a block whose place is that of the
    /// calls. Of several calls at that place, each has to be of another package ([`unsafety::all_outside`]): the ones written
    /// there, and the ones that their bodies wrote there (`tokio::select!` writes `::tokio::count!` and a bare `panic!`).
    fn unsafe_block(&mut self, place: BodyPlace, inside: Inside) {
        let trusted = unsafety::all_outside(self.tree.calls_at(place), self.outside, |name| {
            self.tree.takes(name)
        });
        if !trusted {
            self.refuse(Unsafe::Block, "unsafe block", place, inside);
        }
    }

    /// What an attribute in the code refuses, by its name as the tree has it and, for a `cfg_attr`, by what it adds, which stands in
    /// the text of the piece.
    fn refused_attribute(&self, number: usize) -> Vec<(Unsafe, String)> {
        let attribute = &self.tree.code.attributes[number];
        let path = &attribute.path[..];
        if path == "cfg_attr" {
            let place = attribute.place;
            let text = self
                .text
                .get(place.start as usize..place.end as usize)
                .unwrap_or_default();
            return unsafety::attribute(text);
        }
        match unsafety::decide(path) {
            Some(Decided::Refused(kind)) => vec![(kind, format!("#[{path}]"))],
            _ => Vec::new(),
        }
    }

    fn sites(&mut self) {
        let tree = self.tree;
        let code = &*tree.code;
        for site in &tree.sites.all {
            let (place, inside) = (site.place, site.around);
            let mut gap = |reason, name: &str| {
                self.gap(reason, name, place, inside);
            };
            match site.what {
                SiteKind::Name { path, call, .. } => {
                    let name = tree.name_of(path);
                    let is_call = call.is_some();
                    self.push(Seen::Path { name, is_call }, code.place_of(path), inside);
                }
                SiteKind::Value(call) => {
                    let name = match &code[code[call].callee] {
                        Expr::Path(path) => tree.name_of(*path),
                        Expr::Field { name, .. } => {
                            let name = code.text(*name);
                            let is_number = name.starts_with(|sign: char| sign.is_ascii_digit());
                            if is_number {
                                String::new()
                            } else {
                                name.to_string()
                            }
                        }
                        _ => String::new(),
                    };
                    let called = tree.called.get(&code.sign(code[call].callee));
                    let called = called.and_then(|called| {
                        let mut closures = tree.sites.closures.iter();
                        closures.position(|id| code.number_of(*id) == *called)
                    });
                    match called {
                        Some(number) => self.push(Seen::Closure { name, number }, place, inside),
                        None => self.gap(Reason::FunctionValue, name, place, inside),
                    }
                }
                SiteKind::Operator(id) if can_panic(code[id].kind) => {
                    self.push(Seen::Panic, place, inside);
                }
                // What they run is in the graph.
                SiteKind::Method(_)
                | SiteKind::Operator(_)
                | SiteKind::Field(_)
                | SiteKind::For(_) => {}
                SiteKind::Macro(call) => {
                    let name = tree.name_of(code[call].path);
                    match code[call].made {
                        Expanded::Not(NotExpanded::BehindUse) => {
                            gap(Reason::CodeMacro, &format!("{name}{BEHIND_USE}"));
                        }
                        _ => gap(Reason::CodeMacro, &name),
                    }
                    if unsafety::is_asm(&name) {
                        self.refuse(Unsafe::Asm, format!("{name}!"), place, inside);
                    }
                }
                SiteKind::Derive(path) => gap(Reason::CodeMacro, &tree.name_of(path)),
                SiteKind::Unsafe => self.unsafe_block(place, inside),
                SiteKind::GlobImport(block, number) => {
                    let import = &code[block].imports[number];
                    let names = import.path.iter().map(|name| code.text(*name));
                    let path = names.map(|name| format!("{name}::")).collect();
                    self.push(Seen::GlobImport(path), place, inside);
                }
                SiteKind::Attribute(number) => {
                    // A derive is a site of its own.
                    const HARMLESS: [&str; 12] = [
                        "cfg", "cfg_attr", "allow", "expect", "warn", "deny", "forbid", "doc",
                        "derive", "inline", "rustfmt", "must_use",
                    ];
                    let attribute = &code.attributes[number];
                    let path = &attribute.path;
                    let first = path.split("::").next().unwrap_or_default();
                    if attribute.is_open || !HARMLESS.contains(&first) && first != "clippy" {
                        gap(Reason::AttributeMacro, path);
                    }
                    for (kind, name) in self.refused_attribute(number) {
                        self.refuse(kind, name, place, inside);
                    }
                }
                SiteKind::LeftOut(number) => {
                    let conditions = &code.left_out[number].conditions;
                    if conditions.iter().all(|one| can_have(one, self.features)) {
                        let name = conditions.join(", ");
                        self.gap(Reason::LeftOut, name, place, inside);
                    }
                }
                SiteKind::InOneBuild => gap(Reason::LeftOut, "code that one of two builds has"),
                SiteKind::Unread => gap(Reason::Unread, "syntax that is not known"),
            }
        }
    }
}

/// Whether the operator of the language can panic: an overflow, a division by 0, an index past the end. If it is a call instead,
/// what is called says it too.
fn can_panic(kind: OperatorKind) -> bool {
    match kind {
        OperatorKind::Math(own) | OperatorKind::MathAssign(own) => {
            !matches!(own, MathOp::BitXor | MathOp::BitAnd | MathOp::BitOr)
        }
        OperatorKind::Neg | OperatorKind::Index => true,
        OperatorKind::Deref
        | OperatorKind::Not
        | OperatorKind::Try
        | OperatorKind::Await
        | OperatorKind::Equal(_)
        | OperatorKind::Order(_) => false,
    }
}
