//! The functions of a program and what they call, read from what `objdump` says of x86-64 code.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};

use super::cut::{Cut, Cuts};
use super::doors::{Door, Doors};
use super::drops::Below;
use super::names::{Name, around, is_of_rust, is_std, numbers};
use crate::XtaskError;
use crate::compare_rustc::failed;
use crate::reach::closures::Number;

/// Something that a function can reach.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Entry {
    /// A call of which the target is not known.
    Unknown,
    Door(Door),
    /// A function that is not written in Rust.
    Foreign(String),
    Assembler,
}

impl fmt::Display for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => write!(f, "unknown"),
            Self::Door(door) => write!(f, "{}: {}", door.kind, door.path),
            Self::Foreign(name) => write!(f, "foreign code: {name}"),
            Self::Assembler => write!(f, "foreign code: a system call in assembler"),
        }
    }
}

/// What stands in the code of a function.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Call {
    To(u64),
    /// Through a place in memory that holds the target.
    Slot(u64),
    /// A name outside of the program.
    Named(String),
    /// Through a register or a table that only the run knows.
    Open,
    /// The address of a function or of data is taken.
    Address(u64),
    /// The same from a place in memory.
    Load(u64),
    System,
}

/// What a place in memory holds when the program starts.
#[derive(Debug, Clone)]
enum Slot {
    At(u64),
    Named(String),
}

struct Function {
    text: String,
    name: Name,
    calls: Vec<Call>,
}

impl Function {
    /// Code of `std` without type arguments. It can run ours only if it is given a pointer to it.
    fn is_closed(&self) -> bool {
        let brackets = self.text.matches('<').count();
        let own = usize::from(self.text.starts_with('<'));
        self.is_rust()
            && is_std(self.name.package())
            && brackets <= own
            && !self.text.contains("{closure")
    }

    /// The package that it is of, or that of the value for `core::ptr::drop_glue::<a::B>`.
    fn works_for(&self) -> String {
        let glue = self.text.strip_prefix("core::ptr::drop_glue::<");
        let name = glue.map(|of| Name::read(of.trim_start_matches(['[', '('])));
        name.as_ref().unwrap_or(&self.name).package().to_string()
    }

    fn is_rust(&self) -> bool {
        self.text.contains("::")
    }
}

/// The numbers of the functions with a name.
type ByName = HashMap<String, Vec<u32>>;

pub struct Program {
    functions: Vec<Function>,
    calls: Vec<Vec<u32>>,
    /// What each function reaches with its own calls, by the number in `entries`.
    direct: Vec<Vec<usize>>,
    entries: Vec<Entry>,
    /// A bit for each entry, `width` numbers for each function.
    reached: Vec<u64>,
    width: usize,
    /// Whether what a function reaches is only in tables that it fills: see [`Self::only_fills_tables`].
    fills_tables: Vec<bool>,
    by_key: ByName,
    by_loose: ByName,
}

impl Program {
    /// `ours` are the packages whose pieces are judged.
    pub fn read(
        file: &Path,
        doors: &Doors,
        cut: &Cuts,
        ours: &HashSet<String>,
    ) -> Result<Self, XtaskError> {
        Ok(Code::read(file)?.program(doors, cut, ours))
    }

    /// The same for the bottom of `std`: nothing but panics is left out, `Entry::Foreign` is only what `std` names, and the walk ends
    /// before each function on the list.
    pub fn bottom(
        file: &Path,
        doors: &Doors,
        cut: &Cuts,
        ours: &HashSet<String>,
    ) -> Result<Self, XtaskError> {
        Ok(Code::read(file)?.bottom(doors, cut, ours))
    }

    /// What our functions reach, and those of `std` where it is entered: they are called from outside, or nobody calls them.
    pub fn first(&self) -> Vec<(Entry, &str, bool)> {
        let mut inner = vec![false; self.functions.len()];
        let mut outer = vec![false; self.functions.len()];
        for (at, calls) in self.calls.iter().enumerate() {
            let by = match is_std(self.functions[at].name.package()) {
                true => &mut inner,
                false => &mut outer,
            };
            calls.iter().for_each(|to| by[*to as usize] = true);
        }
        let own: HashSet<_> = self.by_key.values().flatten().collect();
        let mut found = Vec::new();
        for (at, function) in self.functions.iter().enumerate() {
            let is_ours = own.contains(&(at as u32));
            let is_entry = is_std(function.name.package()) && (outer[at] || !inner[at]);
            if is_ours || is_entry {
                let reached = self.reached(at).into_iter();
                found.extend(reached.map(|entry| (entry, &function.name.path[..], is_ours)));
            }
        }
        found
    }

    /// The functions that a piece has become. `is_other`: whether a piece has this key. Two types can have one name in two modules,
    /// and then a function that is the other's by its whole path is not this one's.
    pub fn named(&self, name: &Name, is_other: impl Fn(&str) -> bool) -> Vec<usize> {
        let to_place = |at: &u32| *at as usize;
        if let Some(exact) = self.by_key.get(&name.key()) {
            return exact.iter().map(to_place).collect();
        }
        let loose = name
            .loose_key()
            .and_then(|key| self.by_loose.get(&key))
            .into_iter();
        let mut found: Vec<_> = loose.flatten().map(to_place).collect();
        found.retain(|at| !is_other(&self.functions[*at].name.key()));
        found
    }

    /// Those of them that can be this closure.
    pub fn numbered(
        &self,
        name: &Name,
        number: &Number,
        is_other: impl Fn(&str) -> bool,
    ) -> Vec<usize> {
        let mut found = self.named(name, is_other);
        found.retain(|at| {
            let numbers = numbers(&self.functions[*at].name.path);
            numbers.is_none_or(|numbers| number.can_be(&numbers))
        });
        found
    }

    /// How many different closures a function has here. All have one name in the pieces.
    pub fn versions(&self, closure: &Name, is_other: impl Fn(&str) -> bool) -> usize {
        let paths = self
            .named(closure, is_other)
            .into_iter()
            .map(|at| &self.functions[at].name.path);
        paths.collect::<HashSet<_>>().len()
    }

    /// The functions of our packages with this name, in any module.
    pub fn ending(&self, name: &str) -> Vec<usize> {
        let end = format!("::{name} as ");
        let found = self.by_key.iter().filter(|(key, _)| key.ends_with(&end));
        found
            .flat_map(|(_, at)| at)
            .map(|at| *at as usize)
            .collect()
    }

    /// `n as &dyn Node` puts the methods of a type into a table and runs none of them. They count as reached, as somebody can call
    /// them from there. But such a call has no known target. So where neither a function that is called leads to the list nor
    /// something unknown runs, also not in a panic or in what `cut.txt` accepts, they do not run.
    pub fn only_fills_tables(&self, function: usize) -> bool {
        self.fills_tables[function]
    }

    pub fn reached(&self, function: usize) -> BTreeSet<Entry> {
        let bits = &self.reached[function * self.width..][..self.width];
        let numbers = 0..self.entries.len();
        let there = numbers.filter(|number| bits[number / 64] >> (number % 64) & 1 == 1);
        there.map(|number| self.entries[number].clone()).collect()
    }

    /// Each `Drop` impl of an outside package with its package, its type, and what it reaches without the types of others.
    pub fn drops(
        &self,
        below: &Below,
        ours: &HashSet<String>,
    ) -> Vec<(String, String, BTreeSet<Entry>)> {
        let mut found = Vec::new();
        for (at, function) in self.functions.iter().enumerate() {
            let package = function.name.package();
            let of = function.name.path.strip_suffix("::drop");
            let is_drop = function.name.of_trait.as_deref() == Some("core::ops::drop::Drop");
            let is_outside = !is_std(package) && !ours.contains(package);
            let (Some(of), true) = (of, is_drop && is_outside) else {
                continue;
            };
            let mut seen = HashSet::from([at]);
            let mut next = vec![at];
            let mut reached = BTreeSet::new();
            while let Some(at) = next.pop() {
                reached.extend(self.direct[at].iter().copied());
                for to in &self.calls[at] {
                    let to = *to as usize;
                    if below.has(package, &self.functions[to].works_for()) && seen.insert(to) {
                        next.push(to);
                    }
                }
            }
            let reached = reached.into_iter().map(|entry| self.entries[entry].clone());
            found.push((package.to_string(), of.to_string(), reached.collect()));
        }
        found
    }

    /// Whether a way from a function steps from outside into code that is protected and no entry point: the rule of
    /// `xtask/reach/protected.txt`. What protected code does itself is allowed.
    pub fn steps_into(
        &self,
        function: usize,
        is_protected: impl Fn(&str) -> bool,
        is_entry: impl Fn(&str) -> bool,
    ) -> bool {
        let mut seen = HashSet::from([function]);
        let mut next = vec![function];
        while let Some(at) = next.pop() {
            for to in self.calls[at].iter().map(|to| *to as usize) {
                let path = &self.functions[to].name.path;
                match is_protected(path) {
                    true if !is_entry(path) => return true,
                    true => {}
                    false if seen.insert(to) => next.push(to),
                    false => {}
                }
            }
        }
        false
    }

    /// The shortest way from a function to an entry.
    pub fn way(&self, function: usize, entry: &Entry) -> Option<Vec<String>> {
        let entry = self.entries.iter().position(|own| own == entry)?;
        let mut from: HashMap<usize, Option<usize>> = HashMap::from([(function, None)]);
        let mut next = VecDeque::from([function]);
        while let Some(at) = next.pop_front() {
            if self.direct[at].contains(&entry) {
                let way = std::iter::successors(Some(at), |at| from[at]);
                let texts = way.map(|at| self.functions[at].text.chars().take(200).collect());
                let mut texts: Vec<_> = texts.collect();
                texts.reverse();
                return Some(texts);
            }
            for to in &self.calls[at] {
                from.entry(*to as usize).or_insert_with(|| {
                    next.push_back(*to as usize);
                    Some(at)
                });
            }
        }
        None
    }
}

struct Code {
    functions: Vec<Function>,
    /// The number of the function at an address.
    at: HashMap<u64, u32>,
    slots: HashMap<u64, Slot>,
}

/// A call after its target was looked up.
#[derive(Clone)]
enum Target {
    Function(u32),
    /// One in a table whose address is taken, such as that of a `dyn`.
    InTable(u32),
    Named(String),
    Open,
    System,
}

impl Code {
    fn read(file: &Path) -> Result<Self, XtaskError> {
        let (mut functions, at) = functions(file)?;
        let mut slots = slots(file)?;
        // A shared library calls its own functions by name.
        let own = own_symbols(file)?;
        for function in &mut functions {
            for call in &mut function.calls {
                if let Call::Named(name) = call
                    && let Some(place) = own.get(name)
                {
                    *call = Call::To(*place);
                }
            }
        }
        for slot in slots.values_mut() {
            if let Slot::Named(name) = slot
                && let Some(place) = own.get(name)
            {
                *slot = Slot::At(*place);
            }
        }
        Ok(Self {
            functions,
            at,
            slots,
        })
    }

    fn targets(&self, function: &Function) -> Vec<Target> {
        let mut found = Vec::new();
        let called = |to: &u64| {
            self.at
                .get(to)
                .map_or(Target::Open, |to| Target::Function(*to))
        };
        for call in &function.calls {
            match call {
                Call::To(to) => found.push(called(to)),
                Call::Named(name) => found.push(Target::Named(name.clone())),
                Call::Open => found.push(Target::Open),
                Call::System => found.push(Target::System),
                Call::Slot(slot) => found.push(match self.slots.get(slot) {
                    Some(Slot::Named(name)) => Target::Named(name.clone()),
                    Some(Slot::At(to)) => called(to),
                    None => Target::Open,
                }),
                Call::Address(place) => self.given(*place, &mut found),
                Call::Load(slot) => match self.slots.get(slot) {
                    Some(Slot::Named(name)) => found.push(Target::Named(name.clone())),
                    Some(Slot::At(to)) => self.given(*to, &mut found),
                    None => self.given(*slot, &mut found),
                },
            }
        }
        found
    }

    /// A function whose address is taken, or all in a table such as that of a `dyn`: its drop, size, alignment and methods.
    fn given(&self, place: u64, found: &mut Vec<Target>) {
        if let Some(function) = self.at.get(&place) {
            found.push(Target::Function(*function));
            return;
        }
        let function = |number: u64| match self.slots.get(&(place + 8 * number)) {
            Some(Slot::At(to)) => self.at.get(to).copied(),
            _ => None,
        };
        let is_empty = |number: u64| !self.slots.contains_key(&(place + 8 * number));
        let first = function(0);
        found.extend(first.map(Target::InTable));
        let start = match () {
            // Without the first condition the place in the source that a panic names is taken for a table.
            () if (is_empty(0) || first.is_some()) && is_empty(1) && is_empty(2) => 3,
            () if first.is_some() => 1,
            () => return,
        };
        let others = (start..).map_while(function);
        found.extend(others.map(Target::InTable));
    }

    /// Code of Rust that `std` can only run because somebody gave it to the program, such as an allocator of ours or of a package.
    fn is_foreign_to_std(&self, function: u32) -> bool {
        let function = &self.functions[function as usize];
        function.is_rust() && !is_of_rust(function.name.package())
    }

    /// Code of `std` that runs none of ours, unless it calls something unknown: what has no type arguments, and all that this
    /// calls. The second number says whether it does, itself or further down.
    fn closed(&self, targets: &[Vec<Target>], cuts: &[Option<Cut>]) -> (Vec<bool>, Vec<bool>) {
        let count = self.functions.len();
        let mut closed: Vec<_> = self.functions.iter().map(Function::is_closed).collect();
        let mut above = vec![Vec::new(); count];
        let mut hiding = vec![false; count];
        let mut next: Vec<_> = (0..count).filter(|at| closed[*at]).collect();
        let mut found = Vec::new();
        while let Some(at) = next.pop() {
            // What is given to such a function is seen where it is given, and the others are left out.
            if cuts[at].is_some() {
                continue;
            }
            for target in &targets[at] {
                match target {
                    Target::Open => hiding[at] = true,
                    // Such as an allocator.
                    Target::Function(to) | Target::InTable(to) if self.is_foreign_to_std(*to) => {
                        hiding[at] = true;
                    }
                    Target::Function(to) | Target::InTable(to) => {
                        let to = *to as usize;
                        above[to].push(at);
                        if !closed[to] && self.functions[to].is_rust() {
                            closed[to] = true;
                            next.push(to);
                        }
                    }
                    _ => {}
                }
            }
            if hiding[at] {
                found.push(at);
            }
        }
        while let Some(at) = found.pop() {
            for from in &above[at] {
                if !hiding[*from] {
                    hiding[*from] = true;
                    found.push(*from);
                }
            }
        }
        (closed, hiding)
    }

    fn bottom(self, doors: &Doors, cut: &Cuts, ours: &HashSet<String>) -> Program {
        // Without memory a program ends with a message, as after a panic. Nearly each function can come there.
        const NO_MEMORY: [&str; 3] = [
            "alloc::alloc::handle_alloc_error",
            "alloc::raw_vec::handle_error",
            "__rustc::__rust_alloc_error_handler",
        ];
        let is_panic = |name: &str| cut.of(name) == Some(Cut::Panic) || NO_MEMORY.contains(&name);
        let mut entries = Entries::default();
        let mut calls = vec![Vec::new(); self.functions.len()];
        let mut direct = vec![Vec::new(); self.functions.len()];
        for (at, function) in self.functions.iter().enumerate() {
            let by_std = is_std(function.name.package());
            if !function.is_rust() || is_panic(&function.name.path) {
                continue;
            }
            for target in self.targets(function) {
                let name = match target {
                    Target::Function(to) | Target::InTable(to) => {
                        let callee = &self.functions[to as usize];
                        let path = &callee.name.path;
                        let arch = path.strip_prefix("core::core_arch::");
                        match (callee.is_rust(), arch) {
                            (false, _) => callee.text.clone(),
                            (true, Some(arch)) => format!("std::arch::{arch}"),
                            _ if doors.of(&callee.name).is_some() || is_panic(path) => continue,
                            _ => {
                                calls[at].push(to);
                                continue;
                            }
                        }
                    }
                    Target::Named(name) => name,
                    Target::Open | Target::System => continue,
                };
                if by_std || name.starts_with("std::arch::") {
                    direct[at].push(entries.number(Entry::Foreign(name)));
                }
            }
        }
        let fills_tables = vec![false; self.functions.len()];
        self.walked(calls, direct, entries, fills_tables, ours)
    }

    fn program(self, doors: &Doors, cut: &Cuts, ours: &HashSet<String>) -> Program {
        let count = self.functions.len();
        let targets = self.functions.iter().map(|function| self.targets(function));
        let mut targets: Vec<_> = targets.collect();
        let names = self.functions.iter().map(|function| &function.name);
        let mut cuts: Vec<_> = names.map(|name| cut.of(&name.path)).collect();
        let is_given = |target: &Target| matches!(target, Target::Function(at) | Target::InTable(at) if self.is_foreign_to_std(*at));
        // With another allocator than that of `std`, nearly all of `std` runs it, so nothing but panics is left out.
        let mut memory = (0..count).filter(|at| cuts[*at] == Some(Cut::Memory));
        if memory.any(|at| targets[at].iter().any(is_given)) {
            cuts.iter_mut()
                .for_each(|cut| *cut = cut.filter(|cut| *cut == Cut::Panic));
        }
        let (calls, direct, entries) = self.graph(&targets, &cuts, doors, cut);

        // The same without tables, and with nothing left out that runs what it is given: `unwrap` prints the error from a table.
        for all in &mut targets {
            all.retain(|target| !matches!(target, Target::InTable(_)));
        }
        for cut in &mut cuts {
            *cut = cut.filter(|cut| *cut == Cut::Memory);
        }
        let (mut by_calls, by_itself, _) = self.graph(&targets, &cuts, doors, cut);
        self.add_closures(&mut by_calls);
        let by_itself: Vec<_> = by_itself
            .iter()
            .map(|all| if all.is_empty() { vec![] } else { vec![0] })
            .collect();
        let runs = spread(&by_calls, &by_itself, 1);
        let fills_tables = runs.iter().map(|runs| *runs == 0).collect();
        self.walked(calls, direct, entries, fills_tables, ours)
    }

    /// For each function those of its calls that are followed, and what it reaches by itself.
    fn graph(
        &self,
        targets: &[Vec<Target>],
        cuts: &[Option<Cut>],
        doors: &Doors,
        cut: &Cuts,
    ) -> (Vec<Vec<u32>>, Vec<Vec<usize>>, Entries) {
        let count = self.functions.len();
        let is_left_out = |at: usize| cuts[at].is_some_and(|cut| cut != Cut::Given);
        let (closed, hiding) = self.closed(targets, cuts);

        let mut entries = Entries::default();
        let mut calls = vec![Vec::new(); count];
        let mut direct = vec![Vec::new(); count];
        for (at, function) in self.functions.iter().enumerate() {
            if closed[at] || !function.is_rust() || is_left_out(at) {
                continue;
            }
            let own = function.name.package();
            for target in &targets[at] {
                let to = match target {
                    Target::Open if cuts[at].is_some() => continue,
                    Target::Open => {
                        direct[at].push(entries.number(Entry::Unknown));
                        continue;
                    }
                    Target::System => {
                        direct[at].push(entries.number(Entry::Assembler));
                        continue;
                    }
                    Target::Named(name) => {
                        if cut.of(name).is_none() {
                            direct[at].push(entries.number(Entry::Foreign(name.clone())));
                        }
                        continue;
                    }
                    Target::Function(to) | Target::InTable(to) if is_left_out(*to as usize) => {
                        continue;
                    }
                    Target::Function(to) | Target::InTable(to) => *to,
                };
                let callee = &self.functions[to as usize];
                if !callee.is_rust() {
                    direct[at].push(entries.number(Entry::Foreign(callee.text.clone())));
                    continue;
                }
                let by = callee.name.package();
                // The list says what a function does for its caller. What a package does inside itself is not on it, unless
                // `std` was given the function.
                let is_asked = match is_std(by) {
                    true => !is_std(own) || function.text.contains(&callee.name.path),
                    false => own != by,
                };
                let door = doors.of(&callee.name);
                if let Some(door) = door.filter(|_| is_asked) {
                    direct[at].push(entries.number(Entry::Door(door.clone())));
                }
                match closed[to as usize] {
                    _ if is_std(by) && door.is_some() => {}
                    true if hiding[to as usize] => direct[at].push(entries.number(Entry::Unknown)),
                    true => {}
                    false => calls[at].push(to),
                }
            }
        }
        (calls, direct, entries)
    }

    fn walked(
        self,
        mut calls: Vec<Vec<u32>>,
        direct: Vec<Vec<usize>>,
        entries: Entries,
        fills_tables: Vec<bool>,
        ours: &HashSet<String>,
    ) -> Program {
        self.add_closures(&mut calls);
        for all in &mut calls {
            all.sort_unstable();
            all.dedup();
        }

        let width = entries.all.len().div_ceil(64).max(1);
        let reached = spread(&calls, &direct, width);
        let (mut by_key, mut by_loose) = (ByName::new(), ByName::new());
        for (at, function) in self.functions.iter().enumerate() {
            if ours.contains(function.name.package()) {
                by_key
                    .entry(function.name.key())
                    .or_default()
                    .push(at as u32);
                let loose = function.name.loose_key();
                if let Some(key) = loose {
                    by_loose.entry(key).or_default().push(at as u32);
                }
            }
        }
        Program {
            functions: self.functions,
            calls,
            direct,
            entries: entries.all,
            reached,
            width,
            fills_tables,
            by_key,
            by_loose,
        }
    }

    /// A closure counts for the function that it is written in, also if that only makes it. The code of an `async fn` is one,
    /// too. In the same way it counts for the closures around it. Not for `std`, which is not judged.
    fn add_closures(&self, calls: &mut [Vec<u32>]) {
        let mut closures: HashMap<&str, Vec<u32>> = HashMap::new();
        for (at, function) in self.functions.iter().enumerate() {
            let (mut text, outer) = (&function.text[..], around(&function.text));
            if is_std(function.name.package()) {
                continue;
            }
            while text != outer
                && let Some((before, _)) = text.rsplit_once("::")
            {
                closures.entry(before).or_default().push(at as u32);
                text = before;
            }
        }
        for (at, function) in self.functions.iter().enumerate() {
            let own = closures.get(&function.text[..]);
            calls[at].extend(own.into_iter().flatten());
        }
    }
}

#[derive(Default)]
struct Entries {
    all: Vec<Entry>,
    numbers: BTreeMap<Entry, usize>,
}

impl Entries {
    fn number(&mut self, entry: Entry) -> usize {
        *self.numbers.entry(entry).or_insert_with_key(|entry| {
            self.all.push(entry.clone());
            self.all.len() - 1
        })
    }
}

/// Gives each function what those reach that it calls.
fn spread(calls: &[Vec<u32>], direct: &[Vec<usize>], width: usize) -> Vec<u64> {
    let mut reached = vec![0; calls.len() * width];
    let mut above = vec![Vec::new(); calls.len()];
    for (at, all) in calls.iter().enumerate() {
        all.iter().for_each(|to| above[*to as usize].push(at));
    }
    let mut next = VecDeque::new();
    let mut is_waiting = vec![false; calls.len()];
    for (at, own) in direct.iter().enumerate().filter(|(_, own)| !own.is_empty()) {
        for entry in own {
            reached[at * width + entry / 64] |= 1 << (entry % 64);
        }
        next.push_back(at);
        is_waiting[at] = true;
    }
    while let Some(at) = next.pop_front() {
        is_waiting[at] = false;
        for from in &above[at] {
            let mut is_new = false;
            for part in 0..width {
                let old = reached[from * width + part];
                let new = old | reached[at * width + part];
                reached[from * width + part] = new;
                is_new |= new != old;
            }
            if is_new && !is_waiting[*from] {
                is_waiting[*from] = true;
                next.push_back(*from);
            }
        }
    }
    reached
}

/// The lines that `objdump` writes.
fn asked(args: &[&str], file: &Path, read: impl FnMut(&str)) -> Result<(), XtaskError> {
    lines_of("objdump", args, file, read)
}

/// The functions that a file defines for others, by their name in it.
fn own_symbols(file: &Path) -> Result<HashMap<String, u64>, XtaskError> {
    let mut own = HashMap::new();
    lines_of("nm", &["-D", "--defined-only"], file, |line| {
        let mut parts = line.split_whitespace();
        if let (Some(place), Some("T" | "t" | "W"), Some(name)) =
            (parts.next(), parts.next(), parts.next())
            && let Ok(place) = u64::from_str_radix(place, 16)
        {
            let name = name.split('@').next().unwrap_or(name);
            own.insert(name.to_string(), place);
        }
    })?;
    Ok(own)
}

fn lines_of(
    program: &str,
    args: &[&str],
    file: &Path,
    mut read: impl FnMut(&str),
) -> Result<(), XtaskError> {
    let mut child = Command::new(program)
        .args(args)
        .arg(file)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| failed(program, e))?;
    let mut output = BufReader::new(child.stdout.take().expect("it is piped"));
    let mut line = Vec::new();
    while output
        .read_until(b'\n', &mut line)
        .map_err(|e| failed(program, e))?
        > 0
    {
        read(String::from_utf8_lossy(&line).trim_end());
        line.clear();
    }
    let status = child.wait().map_err(|e| failed(program, e))?;
    match status.success() {
        true => Ok(()),
        false => Err(failed(file.display(), status)),
    }
}

fn functions(file: &Path) -> Result<(Vec<Function>, HashMap<u64, u32>), XtaskError> {
    let mut functions: Vec<Function> = Vec::new();
    let mut at = HashMap::new();
    let mut is_known = false;
    let mut registers = Registers::default();
    asked(&["-d", "-C", "--no-show-raw-insn"], file, |line| {
        is_known |= line.ends_with("elf64-x86-64");
        let head = line
            .strip_suffix(">:")
            .and_then(|line| line.split_once(" <"));
        let head =
            head.and_then(|(place, text)| Some((u64::from_str_radix(place, 16).ok()?, text)));
        if let Some((place, text)) = head {
            at.insert(place, functions.len() as u32);
            functions.push(Function {
                text: text.to_string(),
                name: Name::read(text),
                calls: Vec::new(),
            });
            registers = Registers::default();
        } else if let (Some((_, code)), Some(function)) =
            (line.split_once(":\t"), functions.last_mut())
        {
            function.calls.extend(registers.read(code));
        }
    })?;
    if !is_known || functions.is_empty() {
        return Err(failed(file.display(), "no x86-64 code with symbols"));
    }
    for function in &mut functions {
        function.calls.sort();
        function.calls.dedup();
    }
    Ok((functions, at))
}

/// Known addresses in registers: without optimization a target is often loaded first and then called.
#[derive(Default)]
struct Registers {
    known: HashMap<String, Call>,
    /// The last instruction was an `add`, as before the jump of a `match`.
    was_add: bool,
}

/// These keep their value while another function runs.
const KEPT: [&str; 6] = ["rbx", "rbp", "r12", "r13", "r14", "r15"];

impl Registers {
    /// `call   24a3009 <a::b>` and the like.
    fn read(&mut self, code: &str) -> Option<Call> {
        let (word, rest) = code.split_once(char::is_whitespace).unwrap_or((code, ""));
        let rest = rest.trim_start();
        let was_add = std::mem::replace(&mut self.was_add, word == "add");
        let (operands, place) = match rest.split_once(" # ") {
            Some((operands, comment)) => (operands.trim_end(), address(comment.trim_start())),
            None => (rest, None),
        };
        match word {
            "call" | "jmp" => {
                let call = self.target(operands, place, word == "jmp", was_add)?;
                self.known
                    .retain(|register, _| KEPT.contains(&&register[..]));
                Some(call)
            }
            "syscall" => Some(Call::System),
            // Two registers change.
            "xchg" | "cmpxchg" | "xadd" | "lock" => {
                self.known.clear();
                None
            }
            _ => {
                let target = Self::whole(operands.rsplit([',', ' ']).next()?.strip_prefix('%')?);
                self.known.remove(&target);
                let place = place?;
                let (known, call) = match word {
                    "lea" => (Call::To(place), Call::Address(place)),
                    "mov" => (Call::Slot(place), Call::Load(place)),
                    _ => return None,
                };
                self.known.insert(target, known);
                Some(call)
            }
        }
    }

    /// `eax` and `al` are parts of `rax`.
    fn whole(register: &str) -> String {
        let numbered = register.trim_end_matches(['b', 'w', 'd']);
        let is_numbered =
            numbered.starts_with('r') && numbered.ends_with(|end: char| end.is_ascii_digit());
        let name = register.trim_start_matches(['r', 'e']);
        match name {
            _ if is_numbered => numbered.to_string(),
            "al" | "ah" | "ax" => "rax".to_string(),
            "bl" | "bh" | "bx" => "rbx".to_string(),
            "cl" | "ch" | "cx" => "rcx".to_string(),
            "dl" | "dh" | "dx" => "rdx".to_string(),
            _ => format!("r{}", name.trim_end_matches('l')),
        }
    }

    /// `None` for a jump inside of the function.
    fn target(
        &self,
        operands: &str,
        place: Option<u64>,
        is_jump: bool,
        was_add: bool,
    ) -> Option<Call> {
        if let Some(register) = operands.strip_prefix('*') {
            let known = self.known.get(register.trim_start_matches('%'));
            return match (place, known) {
                (Some(place), _) => Some(Call::Slot(place)),
                (_, Some(known)) => Some(known.clone()),
                // `match` jumps into a table of its own.
                _ if is_jump && was_add => None,
                _ => Some(Call::Open),
            };
        }
        let name = operands
            .split_once(" <")
            .and_then(|(_, name)| name.strip_suffix('>'));
        match name {
            Some(name) if name.contains("@plt") => {
                let name = name.split('@').next().unwrap_or(name);
                Some(Call::Named(name.to_string()))
            }
            Some(name) if is_jump && is_inside(name) => None,
            _ => Some(address(operands).map_or(Call::Open, Call::To)),
        }
    }
}

/// `a::b+0x1f`
fn is_inside(name: &str) -> bool {
    let offset = name.rsplit_once("+0x").map(|(_, offset)| offset);
    offset.is_some_and(|offset| offset.chars().all(|digit| digit.is_ascii_hexdigit()))
}

/// The number at the start.
fn address(text: &str) -> Option<u64> {
    let end = text.find(' ').unwrap_or(text.len());
    u64::from_str_radix(&text[..end], 16).ok()
}

/// `0000 R_X86_64_RELATIVE  *ABS*+0x24` holds an address, `0000 R_X86_64_GLOB_DAT  free@GLIBC_2.2.5` a name.
fn slots(file: &Path) -> Result<HashMap<u64, Slot>, XtaskError> {
    let mut slots = HashMap::new();
    asked(&["-R"], file, |line| {
        let mut parts = line.split_whitespace();
        let (Some(place), Some(_), Some(value)) = (parts.next(), parts.next(), parts.next()) else {
            return;
        };
        let Ok(place) = u64::from_str_radix(place, 16) else {
            return;
        };
        let slot = match value.strip_prefix("*ABS*+0x") {
            Some(value) => u64::from_str_radix(value, 16).ok().map(Slot::At),
            None => value
                .split('@')
                .next()
                .map(|name| Slot::Named(name.to_string())),
        };
        slots.extend(slot.map(|slot| (place, slot)));
    })?;
    Ok(slots)
}
