//! The walk over all that the program and our code can run, and the answers.

use std::collections::{BTreeMap, VecDeque};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use rustc_data_structures::fingerprint::Fingerprint;
// They keep the order in which things came in, so two runs give the same report to the last letter.
use rustc_data_structures::fx::{FxIndexMap as HashMap, FxIndexSet as HashSet};
use rustc_hir::def::DefKind;
use rustc_hir::{CoroutineKind, CoroutineSource};
use rustc_middle::ty::{self, Instance, Ty, TyCtxt, TypeVisitableExt};
use rustc_span::Span;
use rustc_span::def_id::{CrateNum, DefId, DefIndex, DefPathHash, LOCAL_CRATE};

use crate::collect::{Item, Shape, Use, handed_as_types, has_body, pointer_in, shape_of, uses_of};
use crate::given::{Key, Kinds, Site, Types, type_of_open_static};
use crate::lists::{Bottom, Lists, name};
use crate::record;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    /// If this code runs, that can run as well, by a call that names it.
    Calls,
    /// One of several that can stand in a value, or a value that is handed on.
    Could,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    /// The code names it.
    Name,
    /// The code has a value of an open type, and that type names it.
    Type,
}

#[derive(Debug, Clone, Copy)]
enum To {
    Item(usize),
    End(usize),
}

/// Where the walk stops with something to say.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum End {
    Door {
        kind: String,
        line: String,
        name: String,
    },
    /// Protected code, by a way that is no entry point.
    Inside(String),
    Unknown(String),
}

impl End {
    fn rank(&self) -> usize {
        match self {
            End::Door { .. } => 0,
            End::Inside(_) => 1,
            End::Unknown(_) => 2,
        }
    }

    fn text(&self) -> String {
        match self {
            End::Door { kind, line, name } if line == name => format!("{kind}: {name}"),
            End::Door { kind, line, name } => format!("{kind}: {name} ({line})"),
            End::Inside(name) => format!("protected, and no entry point: {name}"),
            End::Unknown(what) => what.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Zone {
    Editable,
    Protected,
    Outside,
}

enum Gate {
    Walk,
    /// Known by hand, or an entry point: nothing counts for the caller.
    Pass,
    Stop(End),
}

struct Edge {
    to: To,
    how: How,
    span: Span,
}

struct Walk<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    lists: &'a Lists,
    ours: &'a HashSet<CrateNum>,
    zones: HashMap<DefId, Zone>,
    items: Vec<Item<'tcx>>,
    numbers: HashMap<Item<'tcx>, usize>,
    edges: Vec<Vec<Edge>>,
    /// Protected code that an item calls by a way that is no entry point.
    inside: Vec<Vec<usize>>,
    panics: Vec<bool>,
    /// What it does also depends on the types that its caller fills in. Then that caller is charged.
    is_open: Vec<bool>,
    ends: Vec<End>,
    end_numbers: HashMap<End, usize>,
    left: Vec<usize>,
    /// Which lines known by hand were used, and how often.
    passed: BTreeMap<String, usize>,
    behind: HashMap<DefId, Vec<(ty::GenericArgs<'tcx>, Item<'tcx>)>>,
    drops: HashMap<Option<DefId>, Vec<Item<'tcx>>>,
    shaped: HashMap<Shape<'tcx>, Vec<Item<'tcx>>>,
    /// Shapes whose pointers turn up as pointers of this shape.
    turned: HashMap<Shape<'tcx>, HashSet<Shape<'tcx>>>,
    /// Shapes with a pointer that was no such pointer before, and one place where it is made.
    unknown_pointers: HashMap<Shape<'tcx>, String>,
    /// Shapes of functions that are judged another way: optional C functions, and those under [given].
    known_pointers: HashSet<Shape<'tcx>>,
    assembly: BTreeMap<String, usize>,
    types: Types<'tcx>,
    /// What an item gets from elsewhere while it runs: from globals and entry points.
    gets: HashMap<usize, Kinds<'tcx>>,
    /// Calls through values, with the items that have one.
    sites: Vec<(Site<'tcx>, HashMap<usize, Span>)>,
    site_numbers: HashMap<Site<'tcx>, usize>,
    /// What each of them can run: all fitting values that are made anywhere in the program.
    fits: Vec<Vec<To>>,
    /// Items of ours that leave the rules of safe Rust. The types say nothing for sure about what these do.
    unsafes: HashMap<DefId, String>,
}

fn id_of(item: Item<'_>) -> DefId {
    match item {
        Item::Fn { instance, .. } => instance.def_id(),
        Item::Static(id) => id,
    }
}

/// The `async fn` of which this is the body, or the item itself.
fn body_of(tcx: TyCtxt<'_>, id: DefId) -> DefId {
    match tcx.coroutine_kind(id) {
        Some(CoroutineKind::Desugared(_, CoroutineSource::Fn)) => tcx.parent(id),
        _ => id,
    }
}

impl<'tcx> Walk<'_, 'tcx> {
    fn zone(&mut self, id: DefId) -> Zone {
        if !self.ours.contains(&id.krate) {
            return Zone::Outside;
        }
        let (tcx, lists) = (self.tcx, self.lists);
        *self
            .zones
            .entry(id)
            .or_insert_with(|| match lists.is_protected(&name(tcx, id)) {
                true => Zone::Protected,
                false => Zone::Editable,
            })
    }

    fn add(&mut self, item: Item<'tcx>) -> usize {
        if let Some(number) = self.numbers.get(&item) {
            return *number;
        }
        let number = self.items.len();
        self.items.push(item);
        self.numbers.insert(item, number);
        self.edges.push(Vec::new());
        self.panics.push(false);
        self.inside.push(Vec::new());
        self.is_open.push(false);
        self.left.push(number);
        number
    }

    fn end(&mut self, end: End) -> usize {
        *self.end_numbers.entry(end).or_insert_with_key(|end| {
            self.ends.push(end.clone());
            self.ends.len() - 1
        })
    }

    fn stop(&mut self, at: usize, end: End, how: How, span: Span) {
        let number = self.end(end);
        self.edges[at].push(Edge {
            to: To::End(number),
            how,
            span,
        });
    }

    fn door(&mut self, from: DefId, id: DefId) -> Option<End> {
        let from_ours = self.ours.contains(&from.krate);
        let (kind, line) = self.lists.door(self.tcx, id, from.krate, from_ours)?;
        Some(End::Door {
            kind: kind.clone(),
            line: line.clone(),
            name: name(self.tcx, id),
        })
    }

    /// `by` says how `at` comes to it. Names count for who writes them. A value that somebody else made was judged by its name there: here
    /// its code is read.
    fn gate(&mut self, at: usize, item: Item<'tcx>, by: By) -> Gate {
        let (from, id) = (id_of(self.items[at]), id_of(item));
        if self.zone(id) == Zone::Protected {
            return match self.zone(from) {
                Zone::Protected => Gate::Walk,
                // A closure in an entry point is none itself: who has it got something that is not on the list.
                _ if self.lists.is_entry(&name(self.tcx, body_of(self.tcx, id))) => Gate::Pass,
                _ => {
                    let to = self.add(item);
                    self.inside[at].push(to);
                    Gate::Stop(End::Inside(name(self.tcx, id)))
                }
            };
        }
        // First the doors, so that nothing that is trusted can open one.
        if by == By::Name
            && let Some(end) = self.door(from, id)
        {
            return Gate::Stop(end);
        }
        if let Some((line, is_panic)) = self.lists.pass(self.tcx, id) {
            *self.passed.entry(line.clone()).or_default() += 1;
            self.panics[at] |= is_panic;
            return Gate::Pass;
        }
        match item {
            Item::Fn {
                instance:
                    Instance {
                        def: ty::InstanceKind::Item(id),
                        ..
                    },
                ..
            } if !has_body(self.tcx, id) => Gate::Stop(End::Unknown(format!(
                "no code to read: {}",
                name(self.tcx, id)
            ))),
            Item::Static(id) if self.tcx.is_foreign_item(id) => Gate::Pass,
            _ => Gate::Walk,
        }
    }

    fn step(&mut self, at: usize, item: Item<'tcx>, how: How, by: By, span: Span) {
        let gate = self.gate(at, item, by);
        // What lies behind an end is read too: the values that it makes can turn up in any `dyn`.
        let is_readable = match item {
            Item::Fn { instance, .. } => match instance.def {
                ty::InstanceKind::Item(id) => has_body(self.tcx, id),
                _ => true,
            },
            Item::Static(id) => !self.tcx.is_foreign_item(id),
        };
        let to = is_readable.then(|| self.add(item));
        match gate {
            Gate::Walk => {
                if let Some(to) = to {
                    self.edges[at].push(Edge {
                        to: To::Item(to),
                        how,
                        span,
                    });
                }
            }
            Gate::Pass => {
                if self.zone(id_of(item)) == Zone::Protected {
                    let back = self.types.handed_back(item);
                    self.get(at, back);
                }
                // `File::open(x)` runs the `as_ref` of `x`, whoever wrote that.
                for one in handed_as_types(self.tcx, item) {
                    self.used(at, one.what, span);
                }
            }
            Gate::Stop(end) => self.stop(at, end, how, span),
        }
    }

    fn get(&mut self, at: usize, kinds: Kinds<'tcx>) {
        let all = self.gets.entry(at).or_default();
        all.all.extend(kinds.all);
        all.is_everything |= kinds.is_everything;
    }

    /// `static X: Option<fn()>` in `extern "C"` with a weak link is the C function `X`, if there is one.
    fn foreign_static(&mut self, at: usize, id: DefId, span: Span) {
        let ty = self.tcx.erase_and_anonymize_regions(
            self.tcx.type_of(id).instantiate_identity().skip_norm_wip(),
        );
        let Some(shape) = pointer_in(self.tcx, ty) else {
            return;
        };
        self.known_pointers.insert(shape);
        if !self.foreign(at, id, None, span) {
            self.unknown_pointers
                .entry(shape)
                .or_insert_with(|| name(self.tcx, id));
        }
    }

    /// Whether the lists say that it is harmless.
    fn foreign(&mut self, at: usize, id: DefId, number: Option<u128>, span: Span) -> bool {
        let tcx = self.tcx;
        let from = id_of(self.items[at]);
        let linked = tcx.codegen_fn_attrs(id).symbol_name;
        let mut symbol = linked.unwrap_or(tcx.item_name(id)).to_string();
        if tcx.is_intrinsic(id, tcx.item_name(id)) {
            symbol = format!("intrinsic:{}", tcx.item_name(id));
        } else if symbol.starts_with("llvm.") {
            symbol = "llvm.*".into();
        }
        if symbol == "syscall" {
            symbol = number.map_or("syscall".into(), |number| format!("syscall:{number}"));
        }
        if let Some(end) = self.door(from, id) {
            self.stop(at, end, How::Calls, span);
            return false;
        }
        let of = tcx.crate_name(id.krate);
        let lists = self.lists;
        let bottom = |name: &str| lists.bottom(name, lists.is_std(from.krate));
        let known = bottom(&symbol).or_else(|| bottom(&format!("{of}::{symbol}")));
        // Everything of one package of C functions: `sqlite3_sys::*`.
        match known.or_else(|| bottom(&format!("{of}::*"))) {
            Some(Bottom::Harmless) => {
                *self.passed.entry(format!("C: {symbol}")).or_default() += 1;
                return true;
            }
            Some(Bottom::Panic) => self.panics[at] = true,
            Some(Bottom::Door) => {
                let end = End::Door {
                    kind: "C function".into(),
                    line: symbol.clone(),
                    name: symbol,
                };
                self.stop(at, end, How::Calls, span);
            }
            None => self.stop(
                at,
                End::Unknown(format!("a C function that nobody judged: {of}::{symbol}")),
                How::Calls,
                span,
            ),
        }
        false
    }

    fn used(&mut self, at: usize, what: Use<'tcx>, span: Span) {
        let runs_a_value = matches!(what, Use::Dyn { .. } | Use::DropDyn(_) | Use::Pointer(_));
        if runs_a_value && self.lists.direct.contains(&id_of(self.items[at])) {
            *self
                .passed
                .entry(name(self.tcx, id_of(self.items[at])))
                .or_default() += 1;
            return;
        }
        match what {
            Use::Call(item) => self.step(at, item, How::Calls, By::Name, span),
            Use::CallBack(item) => self.step(at, item, How::Calls, By::Type, span),
            Use::Named(method) => {
                let from = id_of(self.items[at]);
                if let Some(end) = self.door(from, method) {
                    self.stop(at, end, How::Calls, span);
                }
            }
            Use::Given(Item::Static(id)) if self.tcx.is_foreign_item(id) => {
                self.foreign_static(at, id, span)
            }
            Use::Given(item) => self.step(at, item, How::Could, By::Name, span),
            // Only counts for who makes it: see [given] in the list.
            Use::Shaped(item, shape) if self.is_given(item) => {
                self.known_pointers.insert(shape);
                *self.passed.entry(name(self.tcx, id_of(item))).or_default() += 1;
            }
            Use::Shaped(item, shape) => self.shaped.entry(shape).or_default().push(item),
            Use::Turned(None, to) => {
                let from = id_of(self.items[at]);
                self.unknown_pointers
                    .entry(to)
                    .or_insert_with(|| name(self.tcx, from));
            }
            Use::Turned(Some(from), to) => {
                if from != to {
                    self.turned.entry(to).or_default().insert(from);
                }
            }
            Use::Behind { item, method, args } => {
                self.behind.entry(method).or_default().push((args, item))
            }
            Use::DropBehind(item, of) => self.drops.entry(of).or_default().push(item),
            Use::Dyn { method, args } => {
                let from = id_of(self.items[at]);
                let of = self.tcx.parent(method);
                if self.lists.given.contains(&of) {
                    *self
                        .passed
                        .entry(format!("dyn {}", name(self.tcx, of)))
                        .or_default() += 1;
                    return;
                }
                if self.tcx.item_name(method).as_str() == "type_id" {
                    self.site(at, Site::Peek(of), span);
                }
                match self.door(from, method) {
                    Some(end) => self.stop(at, end, How::Calls, span),
                    None => self.site(at, Site::Dyn { of, method, args }, span),
                }
            }
            Use::DropDyn(of) => self.site(at, Site::Drop(of), span),
            Use::Pointer(shape) => self.site(at, Site::Pointer(shape), span),
            Use::Foreign(id, number) => {
                self.foreign(at, id, number, span);
            }
            Use::Caller(method) => {
                self.is_open[at] = true;
                let from = id_of(self.items[at]);
                if let Some(end) = method.and_then(|method| self.door(from, method)) {
                    self.stop(at, end, How::Calls, span);
                }
            }
            Use::Panics => self.panics[at] = true,
            Use::Assembly => {
                let id = id_of(self.items[at]);
                *self
                    .assembly
                    .entry(self.tcx.crate_name(id.krate).to_string())
                    .or_default() += 1;
                // Of `std` it is trusted: questions to the processor, calculations, and its own locks.
                if !self.lists.is_std(id.krate) && !self.lists.is_known_assembly(self.tcx, id) {
                    self.stop(
                        at,
                        End::Unknown(format!("assembly: {}", name(self.tcx, id))),
                        How::Calls,
                        span,
                    );
                }
            }
            Use::Unknown(what) => {
                let text = format!("{what}, in {}", shown(self.tcx, self.items[at]));
                self.stop(at, End::Unknown(text), How::Calls, span);
            }
        }
    }

    /// A function of a trait, or in a module, of which the list says that it does not matter who gets it.
    fn is_given(&self, item: Item<'tcx>) -> bool {
        let mut at = Some(id_of(item));
        while let Some(id) = at {
            let of = match self.tcx.def_kind(id) {
                DefKind::Impl { of_trait: true } => self.tcx.impl_trait_id(id),
                _ => id,
            };
            if self.lists.given.contains(&of) {
                return true;
            }
            at = self.tcx.opt_parent(id);
        }
        false
    }

    fn read_all(&mut self) {
        while let Some(at) = self.left.pop() {
            let item = self.items[at];
            if let Item::Static(id) = item
                && let Some(ty) = type_of_open_static(self.tcx, id)
            {
                let kinds = self.types.of(ty);
                self.get(at, (*kinds).clone());
            }
            if let Item::Fn { instance, .. } = item
                && instance
                    .args
                    .iter()
                    .any(|one| one.walk().take(4_000).count() == 4_000)
            {
                self.stop(
                    at,
                    End::Unknown("a type that grows without end".into()),
                    How::Calls,
                    self.tcx.def_span(instance.def_id()),
                );
                continue;
            }
            for one in uses_of(self.tcx, item) {
                self.used(at, one.what, one.span);
            }
        }
    }

    fn site(&mut self, at: usize, site: Site<'tcx>, span: Span) {
        let number = *self.site_numbers.entry(site).or_insert_with(|| {
            self.sites.push((site, HashMap::default()));
            self.fits.push(Vec::new());
            self.sites.len() - 1
        });
        self.sites[number].1.entry(at).or_insert(span);
    }

    /// Reads all, and finds what each call through a value can run.
    fn settle(&mut self) {
        let mut done: HashSet<(usize, Item<'tcx>)> = HashSet::default();
        loop {
            self.read_all();
            let mut is_new = false;
            for number in 0..self.sites.len() {
                for item in self.fitting(self.sites[number].0) {
                    if done.insert((number, item)) {
                        is_new = true;
                        let to = self.value(item);
                        self.fits[number].extend(to);
                    }
                }
            }
            // New values can turn up behind these calls.
            if !is_new && self.left.is_empty() {
                break;
            }
        }
        for number in 0..self.sites.len() {
            let Site::Pointer(shape) = self.sites[number].0 else {
                continue;
            };
            let unknown = self
                .unknown_pointers
                .iter()
                .find(|(one, _)| is_same_shape(one, shape))
                .map(|(_, by)| by.clone());
            if let Some(by) = unknown {
                let end = self.end(End::Unknown(format!(
                    "a pointer to a function that is made from something else in {by}: {shape:?}"
                )));
                self.fits[number].push(To::End(end));
            } else if self.fitting(Site::Pointer(shape)).is_empty()
                && !self.known_pointers.contains(&shape)
            {
                if self.lists.never_made.contains(&format!(
                    "fn {}",
                    format!("{shape:?}").trim_matches(['[', ']'])
                )) {
                    *self
                        .passed
                        .entry(format!("never made: {shape:?}"))
                        .or_default() += 1;
                    continue;
                }
                let end = self.end(End::Unknown(format!(
                    "a pointer to a function that is made nowhere: {shape:?}"
                )));
                self.fits[number].push(To::End(end));
            }
        }
    }

    /// Somebody else made this value, and was judged by its name. Here its code is read, also if it is protected.
    fn value(&mut self, item: Item<'tcx>) -> Option<To> {
        let id = id_of(item);
        if self.lists.pass(self.tcx, id).is_some() {
            return None;
        }
        match item {
            Item::Fn {
                instance:
                    Instance {
                        def: ty::InstanceKind::Item(id),
                        ..
                    },
                ..
            } if !has_body(self.tcx, id) => Some(To::End(self.end(End::Unknown(format!(
                "no code to read: {}",
                name(self.tcx, id)
            ))))),
            _ => Some(To::Item(self.add(item))),
        }
    }

    fn fitting(&self, site: Site<'tcx>) -> Vec<Item<'tcx>> {
        match site {
            Site::Dyn { method, args, .. } => {
                let all = self.behind.get(&method).into_iter().flatten();
                let fits = |one: ty::GenericArgs<'tcx>| {
                    one == args
                        || one.types().count() == args.types().count()
                            && one
                                .types()
                                .zip(args.types())
                                .all(|(one, other)| can_be_same(one, other))
                };
                all.filter(|(one, _)| fits(*one))
                    .map(|(_, item)| *item)
                    .collect()
            }
            Site::Drop(of) => self.drops.get(&of).cloned().unwrap_or_default(),
            Site::Pointer(shape) => {
                let mut wanted = vec![shape];
                let mut at = 0;
                while let Some(&to) = wanted.get(at) {
                    let from = self
                        .turned
                        .iter()
                        .filter(|(one, _)| is_same_shape(one, to))
                        .flat_map(|(_, from)| from);
                    let new: Vec<_> = from.copied().filter(|one| !wanted.contains(one)).collect();
                    wanted.extend(new);
                    at += 1;
                }
                let fits = |one: &Shape<'tcx>| wanted.iter().any(|to| is_same_shape(one, to));
                self.shaped
                    .iter()
                    .filter(|(one, _)| fits(one))
                    .flat_map(|(_, items)| items)
                    .copied()
                    .collect()
            }
            Site::Peek(_) => Vec::new(),
        }
    }
}

/// Generic code of ours can make and call pointers whose types are still open. These fit all with as many parameters.
fn is_same_shape<'tcx>(one: Shape<'tcx>, other: Shape<'tcx>) -> bool {
    one == other
        || one.len() == other.len()
            && one
                .iter()
                .zip(other)
                .all(|(one, other)| can_be_same(one, other))
}

/// Whether there are types for the open parameters with which both are the same. "Yes" where it is not sure.
fn can_be_same<'tcx>(one: Ty<'tcx>, other: Ty<'tcx>) -> bool {
    if one == other {
        return true;
    }
    if !one.has_param() && !other.has_param() {
        return false;
    }
    let all = |one: ty::GenericArgs<'tcx>, other: ty::GenericArgs<'tcx>| {
        one.types().count() == other.types().count()
            && one
                .types()
                .zip(other.types())
                .all(|(one, other)| can_be_same(one, other))
    };
    match (*one.kind(), *other.kind()) {
        (ty::Param(_) | ty::Alias(..), _) | (_, ty::Param(_) | ty::Alias(..)) => true,
        (ty::Adt(one, with), ty::Adt(other, also)) => one == other && all(with, also),
        (ty::Ref(_, one, a), ty::Ref(_, other, b)) | (ty::RawPtr(one, a), ty::RawPtr(other, b)) => {
            a == b && can_be_same(one, other)
        }
        (ty::Slice(one), ty::Slice(other)) => can_be_same(one, other),
        (ty::Tuple(one), ty::Tuple(other)) => is_same_shape(one, other),
        _ => std::mem::discriminant(one.kind()) == std::mem::discriminant(other.kind()),
    }
}

/// For each item, which of many things it can come to. One bit for each.
struct Marks {
    words: usize,
    bits: Vec<u64>,
}

impl Marks {
    fn new(items: usize, things: usize) -> Self {
        let words = things.div_ceil(64).max(1);
        Self {
            words,
            bits: vec![0; items * words],
        }
    }

    fn set(&mut self, item: usize, thing: usize) {
        self.bits[item * self.words + thing / 64] |= 1 << (thing % 64);
    }

    fn of(&self, item: usize) -> &[u64] {
        &self.bits[item * self.words..(item + 1) * self.words]
    }

    fn of_mut(&mut self, item: usize) -> &mut [u64] {
        &mut self.bits[item * self.words..(item + 1) * self.words]
    }

    fn spread(&mut self, above: &[Vec<(usize, usize)>]) {
        let mut left: Vec<usize> = (0..above.len())
            .filter(|item| self.of(*item).iter().any(|word| *word != 0))
            .collect();
        let mut is_left = vec![false; above.len()];
        left.iter().for_each(|item| is_left[*item] = true);
        while let Some(at) = left.pop() {
            is_left[at] = false;
            for (one, _) in &above[at] {
                let mut is_new = false;
                for word in 0..self.words {
                    let (from, to) = (
                        self.bits[at * self.words + word],
                        &mut self.bits[one * self.words + word],
                    );
                    is_new |= from & !*to != 0;
                    *to |= from;
                }
                if is_new && !std::mem::replace(&mut is_left[*one], true) {
                    left.push(*one);
                }
            }
        }
    }
}

/// Marks a step into protected code: the number of the item stands in place of that of an edge.
const INSIDE: usize = usize::MAX / 2;

/// For each item the next step to an end, by the shortest way.
fn ways(
    count: usize,
    above: &[Vec<(usize, usize)>],
    starts: Vec<(usize, usize)>,
) -> Vec<Option<(usize, usize)>> {
    // (item, number of its edge)
    let mut next = vec![None; count];
    let mut queue = VecDeque::from(starts);
    while let Some((at, edge)) = queue.pop_front() {
        if next[at].is_none() {
            next[at] = Some((at, edge));
            queue.extend(above[at].iter().filter(|(one, _)| next[*one].is_none()));
        }
    }
    next
}

pub struct Asked<'a> {
    pub lists: &'a Path,
    pub records: &'a Path,
    /// The compiled `std`.
    pub library: &'a Path,
    /// Where Cargo keeps what it loads.
    pub stores: &'a [PathBuf],
    pub out: &'a Path,
    pub protected: Option<&'a Path>,
    pub with_causes: bool,
    /// What of our packages ran while this program was compiled, with all rights of the compiler. No answer about it would be true here.
    pub runs_now: Vec<&'a str>,
}

pub fn judge<'tcx>(tcx: TyCtxt<'tcx>, asked: &Asked<'_>) -> Result<(), String> {
    let start = std::time::Instant::now();
    let lists = Lists::read(
        tcx,
        asked.lists,
        asked.library,
        asked.stores,
        asked.protected,
    )?;
    let mut ours = HashSet::default();
    let mut pieces: Vec<DefId> = Vec::new();
    let mut unsafes = Vec::new();
    let mut names = Vec::new();
    for of in tcx.crates(()).iter().copied().chain([LOCAL_CRATE]) {
        if of != LOCAL_CRATE && lists.is_outside(of) {
            continue;
        }
        if of != LOCAL_CRATE && tcx.crate_dep_kind(of).macros_only() {
            // It is among those that run now.
            continue;
        }
        ours.insert(of);
        unsafes.extend(record::read(
            asked.records,
            tcx.crate_name(of).as_str(),
            tcx.stable_crate_id(of).as_u64(),
        )?);
        let is_piece = |id: DefId| {
            matches!(
                tcx.def_kind(id),
                DefKind::Fn | DefKind::AssocFn | DefKind::Closure
            ) && has_body(tcx, id)
        };
        let all: Vec<DefId> = match of {
            LOCAL_CRATE => tcx.hir_body_owners().map(|id| id.to_def_id()).collect(),
            _ => (0..tcx.num_extern_def_ids(of))
                .map(|index| DefId {
                    krate: of,
                    index: DefIndex::from_usize(index),
                })
                .collect(),
        };
        for id in all {
            if is_piece(id) {
                pieces.push(id);
            }
            if is_piece(id) || matches!(tcx.def_kind(id), DefKind::Static { .. }) {
                names.push(name(tcx, id));
            }
        }
    }
    let unsafe_items = unsafes.iter().filter_map(|one| {
        let hash = DefPathHash(Fingerprint::new(one.hash.0, one.hash.1));
        Some((tcx.def_path_hash_to_def_id(hash)?, one.what.clone()))
    });
    let packages = ours
        .iter()
        .map(|of| tcx.crate_name(*of).to_string())
        .collect();
    let unused = lists.unused(&names, &packages);
    if !unused.is_empty() {
        return Err(format!(
            "protected.txt: these lines fit nothing:\n  {}",
            unused.join("\n  ")
        ));
    }
    let mut walk = Walk {
        tcx,
        lists: &lists,
        ours: &ours,
        zones: HashMap::default(),
        items: Vec::new(),
        numbers: HashMap::default(),
        edges: Vec::new(),
        panics: Vec::new(),
        inside: Vec::new(),
        is_open: Vec::new(),
        ends: Vec::new(),
        end_numbers: HashMap::default(),
        left: Vec::new(),
        passed: BTreeMap::new(),
        behind: HashMap::default(),
        drops: HashMap::default(),
        shaped: HashMap::default(),
        turned: HashMap::default(),
        unknown_pointers: HashMap::default(),
        known_pointers: HashSet::default(),
        assembly: BTreeMap::new(),
        types: Types::new(tcx),
        gets: HashMap::default(),
        sites: Vec::new(),
        site_numbers: HashMap::default(),
        fits: Vec::new(),
        unsafes: unsafe_items.collect(),
    };
    let is_closed = |id: &DefId| {
        let own = body_of(tcx, *id);
        own != *id && {
            let name = name(tcx, own);
            lists.is_protected(&name) && lists.is_entry(&name)
        }
    };
    walk.types.closed = pieces.iter().copied().filter(is_closed).collect();
    // Code before and after `main`, with `main` in it.
    let (main, _) = tcx.entry_fn(()).ok_or("this is no program")?;
    let result = tcx
        .fn_sig(main)
        .instantiate_identity()
        .skip_norm_wip()
        .output();
    let result =
        tcx.erase_and_anonymize_regions(result.no_bound_vars().ok_or("the result of `main`")?);
    let begin = tcx.lang_items().start_fn().ok_or("no start of a program")?;
    let begin = Instance::try_resolve(
        tcx,
        ty::TypingEnv::fully_monomorphized(),
        begin,
        tcx.mk_args(&[result.into()]),
    );
    let begin = begin.ok().flatten().ok_or("no start of this program")?;
    let begin = walk.add(Item::Fn {
        instance: begin,
        within: None,
    });
    let mut numbers = Vec::new();
    for id in &pieces {
        let args = tcx.erase_and_anonymize_regions(ty::GenericArgs::identity_for_item(tcx, *id));
        let within = args.has_param().then(|| tcx.typeck_root_def_id(*id));
        numbers.push(walk.add(Item::Fn {
            instance: Instance::new_raw(*id, args),
            within,
        }));
    }
    // The program calls `main` through a pointer that nobody writes.
    let own_main = walk.add(Item::Fn {
        instance: Instance::mono(tcx, main),
        within: None,
    });
    walk.edges[begin].push(Edge {
        to: To::Item(own_main),
        how: How::Calls,
        span: tcx.def_span(main),
    });
    // Only the start of the program ever has that pointer, and it was just charged for it.
    let own_shape = tcx
        .fn_sig(main)
        .instantiate_identity()
        .skip_norm_wip()
        .map_bound(|sig| sig.inputs_and_output);
    walk.known_pointers.insert(shape_of(tcx, own_shape));
    walk.settle();

    let count = walk.items.len();
    let mut types = std::mem::replace(&mut walk.types, Types::new(tcx));
    let zones: Vec<_> = (0..count)
        .map(|at| walk.zone(id_of(walk.items[at])))
        .collect();
    let (mut above, mut above_sure) = (vec![Vec::new(); count], vec![Vec::new(); count]);
    let mut starts: [Vec<(usize, usize)>; 3] = Default::default();
    let mut sure = Vec::new();
    for (at, edges) in walk.edges.iter().enumerate() {
        for (number, edge) in edges.iter().enumerate() {
            match edge.to {
                To::Item(to) => {
                    above[to].push((at, number));
                    if edge.how == How::Calls {
                        above_sure[to].push((at, number));
                    }
                }
                To::End(end) => {
                    let end = &walk.ends[end];
                    starts[end.rank()].push((at, number));
                    if edge.how == How::Calls && end.rank() < 2 {
                        sure.push((at, number));
                    }
                }
            }
        }
    }
    let sure = ways(count, &above_sure, sure);
    let by_rank = starts.map(|starts| ways(count, &above, starts));
    let rank_of = |at: usize| by_rank.iter().position(|next| next[at].is_some());
    // For values that were made elsewhere. Who names protected code in them is refused for that. Here it matters what they can do, so the
    // way goes on through that code to a door.
    let (mut above_value, mut value_starts) = (above.clone(), Vec::new());
    for (at, all) in walk.inside.iter().enumerate() {
        for to in all {
            above_value[*to].push((at, *to + INSIDE));
        }
    }
    for (at, edges) in walk.edges.iter().enumerate() {
        let is_end = |edge: &Edge| matches!(edge.to, To::End(end) if !matches!(walk.ends[end], End::Inside(_)));
        value_starts.extend(edges.iter().position(is_end).map(|number| (at, number)));
    }
    let as_value = ways(count, &above_value, value_starts);
    let spread = |mut marks: Vec<bool>| {
        let mut left: Vec<_> = (0..count).filter(|at| marks[*at]).collect();
        while let Some(at) = left.pop() {
            for (one, _) in &above[at] {
                if !std::mem::replace(&mut marks[*one], true) {
                    left.push(*one);
                }
            }
        }
        marks
    };
    let (panics, is_open) = (spread(walk.panics.clone()), spread(walk.is_open.clone()));

    // First without the types: what could any value lead to? Calls that come out clean even so need no more work.
    let mut is_dirty: Vec<bool> = as_value.iter().map(Option::is_some).collect();
    let mut is_dirty_site = vec![false; walk.sites.len()];
    loop {
        let is_bad = |to: &To| match to {
            To::Item(to) => is_dirty[*to],
            To::End(_) => true,
        };
        let new: Vec<_> = (0..walk.sites.len())
            .filter(|site| !is_dirty_site[*site] && walk.fits[*site].iter().any(is_bad))
            .collect();
        if new.is_empty() {
            break;
        }
        for site in new {
            is_dirty_site[site] = true;
            walk.sites[site]
                .1
                .keys()
                .for_each(|at| is_dirty[*at] = true);
        }
        is_dirty = spread(is_dirty);
    }
    let is_peek = |site: usize| matches!(walk.sites[site].0, Site::Peek(_));
    let sites: Vec<usize> = (0..walk.sites.len())
        .filter(|site| is_dirty_site[*site] || is_peek(*site))
        .collect();
    let peeks: Vec<usize> = (0..sites.len())
        .filter(|one| is_peek(sites[*one]))
        .collect();

    // Then with the types. One bit for each of these calls: who can come to it, and who can have got a value for it.
    let everything = sites.len();
    let (mut calls, mut gets) = (
        Marks::new(count, everything + 1),
        Marks::new(count, everything + 1),
    );
    let mut by_key: HashMap<Key<'tcx>, Vec<usize>> = HashMap::default();
    for (one, site) in sites.iter().enumerate() {
        walk.sites[*site]
            .1
            .keys()
            .for_each(|at| calls.set(*at, one));
        match walk.sites[*site].0 {
            Site::Dyn { of, .. } | Site::Peek(of) => {
                by_key.entry(Key::Dyn(of)).or_default().push(one)
            }
            Site::Drop(of) => by_key.entry(Key::Drop(of)).or_default().push(one),
            Site::Pointer(_) => {}
        }
    }
    let mark = |bits: &mut [u64], given: &Kinds<'tcx>| {
        let mut set = |one: usize| bits[one / 64] |= 1 << (one % 64);
        for key in &given.all {
            if let Key::Pointer(shape) = key {
                let fits = |one: &usize| matches!(walk.sites[sites[*one]].0, Site::Pointer(other) if is_same_shape(shape, other));
                (0..sites.len()).filter(fits).for_each(&mut set);
            }
            by_key
                .get(key)
                .into_iter()
                .flatten()
                .copied()
                .for_each(&mut set);
        }
        if given.is_everything {
            set(everything);
        }
    };
    for (at, given) in &walk.gets {
        mark(gets.of_mut(*at), given);
    }
    calls.spread(&above);
    gets.spread(&above);
    // The calls through values that this item can come to and has got a value for.
    let handed = |types: &mut Types<'tcx>, at: usize| -> Vec<u64> {
        let mut own = gets.of(at).to_vec();
        mark(&mut own, &types.handed(walk.items[at]));
        let has = |bits: &[u64], one: usize| bits[one / 64] >> (one % 64) & 1 == 1;
        let has_all = has(&own, everything)
            || peeks
                .iter()
                .any(|one| has(&own, *one) && has(calls.of(at), *one));
        calls
            .of(at)
            .iter()
            .zip(own)
            .map(|(calls, own)| if has_all { *calls } else { calls & own })
            .collect()
    };
    // What such a value runs is judged by the same rule: it got what it holds from somebody, and its own types say what that can be.
    let mut bad: Vec<Option<(To, Option<usize>)>> = vec![None; sites.len()];
    let mut runs: Vec<Vec<(usize, Vec<u64>)>> = Vec::new();
    let mut known: HashMap<usize, Vec<u64>> = HashMap::default();
    for (one, site) in sites.iter().enumerate() {
        let mut later = Vec::new();
        for to in &walk.fits[*site] {
            match to {
                To::End(_) => bad[one] = Some((*to, None)),
                To::Item(at) if as_value[*at].is_some() => bad[one] = Some((*to, None)),
                To::Item(at) if is_dirty[*at] => {
                    later.push((
                        *at,
                        known
                            .entry(*at)
                            .or_insert_with(|| handed(&mut types, *at))
                            .clone(),
                    ));
                }
                To::Item(_) => {}
            }
        }
        runs.push(later);
    }
    drop(known);
    let first_bad = |bits: &[u64], bad: &[Option<(To, Option<usize>)>]| {
        (0..bad.len()).find(|one| bits[one / 64] >> (one % 64) & 1 == 1 && bad[*one].is_some())
    };
    // Those with an end first, so that each reason leads on to one that was there before.
    let mut order: Vec<usize> = (0..sites.len()).filter(|one| bad[*one].is_some()).collect();
    loop {
        let before = order.len();
        for one in 0..sites.len() {
            if bad[one].is_none()
                && let Some((at, next)) = runs[one]
                    .iter()
                    .find_map(|(at, bits)| Some((*at, first_bad(bits, &bad)?)))
            {
                bad[one] = Some((To::Item(at), Some(next)));
                order.push(one);
            }
        }
        if order.len() == before {
            break;
        }
    }

    // Generic code of ours, with the types that protected code or the start of the program fills in. Nobody else is charged for these.
    let mut is_used_by_protected = vec![false; count];
    let mut left: Vec<_> = numbers
        .iter()
        .copied()
        .filter(|at| zones[*at] == Zone::Protected)
        .collect();
    left.push(begin);
    while let Some(at) = left.pop() {
        if std::mem::replace(&mut is_used_by_protected[at], true) || zones[at] == Zone::Editable {
            continue;
        }
        left.extend(walk.edges[at].iter().filter_map(|edge| match edge.to {
            To::Item(to) => Some(to),
            To::End(_) => None,
        }));
    }
    let mut filled: HashMap<DefId, Vec<usize>> = HashMap::default();
    for at in (0..count).filter(|at| is_used_by_protected[*at]) {
        if zones[at] == Zone::Editable && matches!(walk.items[at], Item::Fn { within: None, .. }) {
            filled.entry(id_of(walk.items[at])).or_default().push(at);
        }
    }

    #[derive(Clone, Copy)]
    enum Why {
        Protected,
        Sure(usize),
        Made(usize, usize),
        Handed(usize, usize),
        /// It leaves safe Rust. That refuses this piece and so the whole edit, whatever else is said. Who calls it is not refused for it:
        /// what it does is still followed, and the guarantees that the rest needs are gone for all code, not only for the callers.
        Unsafe(DefId),
        Clear,
    }
    let mut why_of = |at: usize| match rank_of(at) {
        _ if sure[at].is_some() => Why::Sure(at),
        Some(rank) => Why::Made(at, rank),
        None if is_dirty[at] => {
            first_bad(&handed(&mut types, at), &bad).map_or(Why::Clear, |one| Why::Handed(at, one))
        }
        None => Why::Clear,
    };
    let mut judged = Vec::new();
    for (id, at) in pieces.iter().copied().zip(numbers.iter().copied()) {
        let name = name(tcx, id);
        let mut why = if walk.lists.is_protected(&name) {
            Why::Protected
        } else {
            why_of(at)
        };
        if matches!(why, Why::Clear) {
            let others = filled
                .get(&id)
                .into_iter()
                .flatten()
                .filter(|other| **other != at);
            why = others
                .map(|other| why_of(*other))
                .find(|why| !matches!(why, Why::Clear))
                .unwrap_or(why);
        }
        let own = tcx.typeck_root_def_id(id);
        if matches!(why, Why::Clear | Why::Made(..) | Why::Handed(..))
            && walk.unsafes.contains_key(&own)
        {
            why = Why::Unsafe(own);
        }
        judged.push((id, at, name, why));
    }
    judged.push((main, begin, "(the program)".to_string(), why_of(begin)));

    // The ways, for people to read.
    let place = |span: Span| {
        let place = tcx
            .sess
            .source_map()
            .span_to_diagnostic_string(span.source_callsite());
        place.split(": ").next().unwrap_or_default().to_string()
    };
    type Steps = Vec<(String, String)>;
    let way = |from: usize, next: &[Option<(usize, usize)>]| -> (Steps, usize, Option<usize>) {
        let (mut at, mut steps) = (from, Vec::new());
        loop {
            let (_, number) = next[at].expect("the way goes on to its end");
            if number >= INSIDE && number != usize::MAX {
                at = number - INSIDE;
                steps.push((shown(tcx, walk.items[at]), String::new()));
                continue;
            }
            // Here is the call that was asked for.
            let Some(edge) = walk.edges[at].get(number) else {
                return (steps, at, None);
            };
            match edge.to {
                To::Item(to) => {
                    steps.push((shown(tcx, walk.items[to]), place(edge.span)));
                    at = to;
                }
                To::End(end) => {
                    steps.push((walk.ends[end].text(), place(edge.span)));
                    return (steps, at, Some(end));
                }
            }
        }
    };
    let label = |one: usize| match walk.sites[sites[one]].0 {
        Site::Dyn { of, .. } => format!("a `dyn {}` that it is handed", name(tcx, of)),
        Site::Drop(of) => format!(
            "the end of a `dyn {}` that it is handed",
            of.map_or("(no trait)".into(), |of| name(tcx, of))
        ),
        Site::Pointer(shape) => format!("a function that it is handed: {shape:?}"),
        Site::Peek(_) => unreachable!("only an aid"),
    };
    let mut wanted: BTreeMap<usize, HashSet<usize>> = BTreeMap::new();
    for one in &order {
        if let Some((To::Item(at), Some(next))) = bad[*one] {
            wanted.entry(next).or_default().insert(at);
        }
    }
    for (_, _, _, why) in &judged {
        if let Why::Handed(at, one) = why {
            wanted.entry(*one).or_default().insert(*at);
        }
    }
    let mut to_call: HashMap<(usize, usize), Steps> = HashMap::default();
    for (one, from) in wanted {
        let places = &walk.sites[sites[one]].1;
        let next = ways(
            count,
            &above,
            places.keys().map(|at| (*at, usize::MAX)).collect(),
        );
        for at in from {
            let (mut steps, last, _) = way(at, &next);
            steps.insert(0, (label(one), String::new()));
            steps.push((String::new(), place(places[&last])));
            to_call.insert((at, one), steps);
        }
    }
    let mut behind: HashMap<usize, Steps> = HashMap::default();
    for one in &order {
        let (to, next) = bad[*one].expect("a reason");
        let steps = match (to, next) {
            (To::End(end), _) => vec![(walk.ends[end].text(), String::new())],
            (To::Item(at), next) => {
                let mut steps = vec![(
                    format!("for example {}", shown(tcx, walk.items[at])),
                    String::new(),
                )];
                match next {
                    None => steps.extend(way(at, &as_value).0),
                    Some(next) => {
                        steps.extend(to_call[&(at, next)].iter().chain(&behind[&next]).cloned())
                    }
                }
                steps
            }
        };
        behind.insert(*one, steps);
    }

    let mut lines = Vec::new();
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut causes: BTreeMap<String, usize> = BTreeMap::new();
    for (id, at, name, why) in judged {
        let (verdict, steps, cause) = match why {
            Why::Protected => ("protected", Vec::new(), None),
            Why::Clear => ("clear", Vec::new(), None),
            Why::Unsafe(own) => {
                let text = format!(
                    "`{}` in {}",
                    walk.unsafes[&own],
                    crate::lists::name(tcx, own)
                );
                (
                    "can't tell",
                    vec![(text, place(tcx.def_span(own)))],
                    Some("`unsafe`".into()),
                )
            }
            Why::Sure(at) | Why::Made(at, _) => {
                let (verdict, next) = match why {
                    // It is known where this leads, only not whether this function itself runs it.
                    Why::Made(_, rank) if rank < 2 => ("holds a door", &by_rank[rank]),
                    Why::Made(_, rank) => ("can't tell", &by_rank[rank]),
                    _ => ("forbidden", &sure),
                };
                let (steps, _, end) = way(at, next);
                (verdict, steps, end.map(|end| walk.ends[end].text()))
            }
            Why::Handed(at, one) => {
                let steps = to_call[&(at, one)]
                    .iter()
                    .chain(&behind[&one])
                    .cloned()
                    .collect();
                ("can't tell", steps, Some(label(one)))
            }
        };
        if name != "(the program)" {
            *counts.entry(verdict).or_default() += 1;
            if let Some(cause) = cause {
                *causes.entry(format!("{verdict:<12}  {cause}")).or_default() += 1;
            }
        }
        let steps: Vec<_> = steps
            .iter()
            .map(|(name, place)| format!("{name} @ {place}"))
            .collect();
        let marks = [
            (panics[at], "can panic"),
            (is_open[at], "the caller decides"),
        ];
        let marks: Vec<_> = marks
            .iter()
            .filter(|(is, _)| *is)
            .map(|(_, text)| *text)
            .collect();
        lines.push(format!(
            "{verdict}\t{name}\t{}\t{}\t{}",
            place(tcx.def_span(id)),
            marks.join(", "),
            steps.join("\t")
        ));
    }
    for name in &asked.runs_now {
        *counts.entry("not judged").or_default() += 1;
        lines.push(format!(
            "not judged\t({name})\t\t\truns while the program is compiled"
        ));
    }
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(asked.out)?;
        std::fs::write(asked.out.join("pieces.txt"), lines.join("\n") + "\n")?;
        let mut file =
            std::io::BufWriter::new(std::fs::File::create(asked.out.join("report.txt"))?);
        for (verdict, count) in &counts {
            writeln!(file, "{verdict}\t{count}")?;
        }
        writeln!(
            file,
            "\nRead: {count} functions with their types, {} steps, {:?}",
            walk.edges.iter().map(Vec::len).sum::<usize>(),
            start.elapsed()
        )?;
        writeln!(
            file,
            "\nWhere the nearest way ends, with the number of functions of ours:"
        )?;
        let mut causes: Vec<_> = causes.iter().collect();
        causes.sort_by_key(|(_, count)| std::cmp::Reverse(**count));
        for (cause, count) in causes {
            writeln!(file, "{count:>7}  {cause}")?;
        }
        if asked.with_causes {
            writeln!(
                file,
                "\nValues that lead to an end by themselves, for each kind of call that can run them:"
            )?;
            for (one, site) in sites.iter().enumerate() {
                let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
                for to in &walk.fits[*site] {
                    if let To::Item(at) = to
                        && as_value[*at].is_some()
                    {
                        let (steps, _, _) = way(*at, &as_value);
                        let last = steps
                            .last()
                            .map(|(text, _)| text.clone())
                            .unwrap_or_default();
                        found
                            .entry(last)
                            .or_default()
                            .push(shown(tcx, walk.items[*at]));
                    }
                }
                if !found.is_empty() {
                    writeln!(file, "= {}", label(one))?;
                }
                for (end, values) in found {
                    writeln!(
                        file,
                        "{:>7}  {end}  <-  {}",
                        values.len(),
                        values[..values.len().min(3)].join("; ")
                    )?;
                }
            }
            writeln!(
                file,
                "\nHow many functions of ours can reach each end at all:"
            )?;
            let mut all = Vec::new();
            let mut by_end: Vec<Vec<(usize, usize)>> = vec![Vec::new(); walk.ends.len()];
            for (at, edges) in walk.edges.iter().enumerate() {
                for (number, edge) in edges.iter().enumerate() {
                    if let To::End(end) = edge.to {
                        by_end[end].push((at, number));
                    }
                }
            }
            for (end, starts) in by_end.into_iter().enumerate() {
                let next = ways(count, &above, starts);
                let ours = numbers.iter().filter(|at| next[**at].is_some()).count();
                all.push((ours, end));
            }
            all.sort_by_key(|(ours, _)| std::cmp::Reverse(*ours));
            for (ours, end) in all.into_iter().filter(|(ours, _)| *ours > 0) {
                writeln!(file, "{ours:>7}  {}", walk.ends[end].text())?;
            }
        }
        writeln!(
            file,
            "\nTrusted by a line of bottom.txt, with the number of places:"
        )?;
        for (line, count) in &walk.passed {
            writeln!(file, "{count:>7}  {line}")?;
        }
        writeln!(file, "\nAssembly, not read: {:?}", walk.assembly)?;
        writeln!(
            file,
            "\nLines of the lists that fit nothing in this build: {}",
            lists.without.join(", ")
        )?;
        writeln!(file, "\n`unsafe` and its like in editable code:")?;
        for one in &unsafes {
            let is_protected = lists.is_protected(&one.within);
            writeln!(
                file,
                "{}\t{}\t{}\t{}",
                if is_protected { "protected" } else { "REFUSED" },
                one.what,
                one.within,
                one.place
            )?;
        }
        file.flush()
    };
    write().map_err(|e| format!("{}: {e}", asked.out.display()))
}

fn shown<'tcx>(tcx: TyCtxt<'tcx>, item: Item<'tcx>) -> String {
    match item {
        Item::Static(id) => name(tcx, id),
        Item::Fn { instance, .. } => match instance.def {
            ty::InstanceKind::Shim(ty::ShimKind::DropGlue(_, Some(ty))) => format!("end of {ty}"),
            _ => name(tcx, instance.def_id()),
        },
    }
}
