//! What rustc runs in a small program, judged against what ploke says it reaches.
//!
//! `cargo xtask check-reach --ask-rustc` lets rustc say of each program in `tests/rustc_reach` whether it opens the door, and
//! which functions of the program's own packages it compiles into it (`-Zprint-mono-items`). That is kept in `*_ran.txt`,
//! one line for a program: its name, `door` or `-`, and the functions apart by `; `.
//!
//! Each of those functions has to be one of the pieces that ploke reaches from `start`, or a gap on the way has to be able to
//! hide it. A function that is neither is **missed**: ploke says it knows what runs, and is wrong. The same functions are
//! matched by the same code in `check-reach --programs` and in the test `what_start_reaches` of `ploke-db`.

use std::collections::{BTreeMap, BTreeSet};

/// A line of a `*_ran.txt` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    pub name: String,
    pub door: bool,
    pub functions: Vec<Function>,
}

/// The names in a list of functions, apart by `; `. The one in `[Lamp; 2]` is part of a name.
pub fn names_of(listed: &str) -> Vec<&str> {
    let (mut names, mut open, mut start) = (Vec::new(), 0usize, 0);
    for (at, sign) in listed.char_indices() {
        match sign {
            '[' => open += 1,
            ']' => open = open.saturating_sub(1),
            ';' if open == 0 && listed[at..].starts_with("; ") => {
                names.push(&listed[start..at]);
                start = at + 2;
            }
            _ => {}
        }
    }
    names.push(&listed[start..]);
    names.retain(|name| !name.is_empty());
    names
}

impl Ran {
    /// All lines of a file. Lines that start with `#` say nothing.
    pub fn read(text: &str) -> Result<Vec<Self>, String> {
        text.lines()
            .filter(|line| !line.starts_with('#') && !line.trim().is_empty())
            .map(|line| {
                let mut parts = line.split('\t');
                let name = parts.next().unwrap_or_default().to_string();
                let door = match parts.next() {
                    Some("door") => true,
                    Some("-") => false,
                    _ => return Err(format!("`{line}`: no `door` or `-` after the name")),
                };
                let listed = parts.next().unwrap_or_default();
                let functions = names_of(listed)
                    .into_iter()
                    .map(Function::parse)
                    .collect::<Result<_, _>>()?;
                Ok(Self {
                    name,
                    door,
                    functions,
                })
            })
            .collect()
    }

    /// By the name of the program.
    pub fn by_name(all: &[Self]) -> BTreeMap<&str, bool> {
        all.iter().map(|ran| (&ran.name[..], ran.door)).collect()
    }
}

/// A part of the way to the code.
#[derive(Debug, Clone)]
pub enum Part {
    /// A module, a function, a type or a named constant. Without the arguments of a generic.
    Named(String),
    /// A closure, by the number that rustc gives it inside the one around it.
    Closure(u32),
    /// `{constant#n}`: a constant without a name.
    Const(u32),
    /// The impl whose method it is: `<Type as Trait>`, or `<impl Trait for Type>`, which rustc writes for a type that is no
    /// path (`impl From<G> for String`, `impl H for u8`) and for an impl inside of code. `bare` says which was written, and
    /// is told apart by nothing but the report.
    Impl {
        ty: Vec<String>,
        of_trait: Option<Vec<String>>,
        bare: bool,
    },
    /// The placeholder of ploke for an impl whose header it does not know: `a::?::go`.
    Unknown,
}

/// Two parts are the same when they name the same thing; whether rustc wrote `impl` before the type does not count.
impl PartialEq for Part {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Named(a), Self::Named(b)) => a == b,
            (Self::Closure(a), Self::Closure(b)) => a == b,
            (Self::Const(a), Self::Const(b)) => a == b,
            (
                Self::Impl { ty, of_trait, .. },
                Self::Impl {
                    ty: b, of_trait: c, ..
                },
            ) => ty == b && of_trait == c,
            (Self::Unknown, Self::Unknown) => true,
            _ => false,
        }
    }
}

impl Eq for Part {}

impl std::hash::Hash for Part {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match self {
            Self::Named(name) => {
                0_u8.hash(state);
                name.hash(state);
            }
            Self::Closure(number) => {
                1_u8.hash(state);
                number.hash(state);
            }
            Self::Const(number) => {
                2_u8.hash(state);
                number.hash(state);
            }
            Self::Impl { ty, of_trait, .. } => {
                3_u8.hash(state);
                ty.hash(state);
                of_trait.hash(state);
            }
            Self::Unknown => 4_u8.hash(state),
        }
    }
}

impl PartialOrd for Part {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Part {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        /// The kinds in a fixed order.
        fn kind(part: &Part) -> u8 {
            match part {
                Part::Named(_) => 0,
                Part::Closure(_) => 1,
                Part::Const(_) => 2,
                Part::Impl { .. } => 3,
                Part::Unknown => 4,
            }
        }
        match (self, other) {
            (Self::Named(a), Self::Named(b)) => a.cmp(b),
            (Self::Closure(a), Self::Closure(b)) | (Self::Const(a), Self::Const(b)) => a.cmp(b),
            (
                Self::Impl { ty, of_trait, .. },
                Self::Impl {
                    ty: b, of_trait: c, ..
                },
            ) => (ty, of_trait).cmp(&(b, c)),
            _ => kind(self).cmp(&kind(other)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Item {
    Named(String),
    Closure(u32),
}

/// A function as rustc names it, taken apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    /// As written in the file.
    pub raw: String,
    /// What is around the code, from the outside.
    pub way: Vec<Part>,
    pub item: Item,
}

impl Function {
    /// `hide::<impl H for L>::hi`, `start::{closure#0}`, `<L<u16> as T>::go`, `g::<L>`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let segments = split_path(raw);
        let (last, before) = segments
            .split_last()
            .ok_or_else(|| format!("`{raw}`: no function"))?;
        let way = before
            .iter()
            .map(|segment| part(segment))
            .collect::<Result<_, _>>()?;
        let item = match part(last)? {
            Part::Named(name) => Item::Named(name),
            Part::Closure(number) => Item::Closure(number),
            _ => return Err(format!("`{raw}`: not a function")),
        };
        Ok(Self {
            raw: raw.to_string(),
            way,
            item,
        })
    }

    /// The numbers of the closures around this one, from the outside, as rustc counts them.
    pub fn closure_numbers(&self) -> Vec<u32> {
        let mut numbers: Vec<_> = self
            .way
            .iter()
            .filter_map(|part| match part {
                Part::Closure(number) => Some(*number),
                _ => None,
            })
            .collect();
        if let Item::Closure(number) = self.item {
            numbers.push(number);
        }
        numbers
    }

    /// Whether the code is that of the piece `key`. [`Key::of`] says how a piece is named.
    pub fn is(&self, key: &Key) -> bool {
        // An inherent impl inside of code, `<impl L>::go` or `hide::<impl L>::go`, is `L::go` in the path of ploke, as an
        // inherent impl outside: the path of an inherent impl is its type, wherever the impl stands.
        if let [
            ..,
            Part::Impl {
                ty,
                of_trait: None,
                bare: true,
            },
        ] = self.way.as_slice()
            && let [Part::Named(path)] = key.function.way.as_slice()
            && ty
                .last()
                .is_some_and(|ty| same_name(Some(ty.as_str()), Some(path.as_str()), false))
            && key.closure.is_none()
        {
            return self.item == key.function.item;
        }
        match (&self.item, &key.closure) {
            (Item::Closure(_), Some(closure)) => {
                same_way(&self.way, &key.function.way, false)
                    && closure.can_be(&self.closure_numbers())
            }
            (Item::Closure(_), None) => false,
            // The whole way counts: `<L as T>::go` is an impl beside its type or its trait, and is not one inside of code,
            // which rustc writes `hide::<impl T for L>::go` (`default_print_impl_path`, `rustc_middle/src/ty/print/mod.rs`).
            // That one is `<app::L as T>::go` in the path of ploke, where an impl has no way of its own, and is matched
            // strictly: rustc writes the arguments of its trait, and a piece of ploke that writes none can be another impl
            // (`PartialEq<u8> for L` in code beside `PartialEq for L`).
            _ => {
                let in_code = self.way_from_code().len() != self.way.len();
                same_way(self.way_from_code(), &key.function.way_from_code(), in_code)
                    && self.item == key.function.item
            }
        }
    }

    /// The way without the code around an impl inside of it, which rustc writes in the form of an impl: `hide::<impl T for
    /// L>::go` and `<app::L as T>::go` are then the same, an impl for a type and a trait, of which there is one.
    fn way_from_code(&self) -> &[Part] {
        let in_code =
            self.way.len() > 1 && matches!(self.way.last(), Some(Part::Impl { bare: true, .. }));
        match in_code {
            true => &self.way[self.way.len() - 1..],
            false => &self.way[..],
        }
    }

    /// With the type and the trait of each impl by their last name only, as the path of ploke has them: `<L as T>::go` and
    /// `<ext::L as T>::go` are the same. The arguments of that last name stay (`V<u16>`), see [`same_name`].
    pub fn normal(&self) -> Self {
        let last = |path: &[String]| {
            path.last()
                .map(|last| vec![last.clone()])
                .unwrap_or_default()
        };
        Self {
            raw: self.raw.clone(),
            way: self
                .way
                .iter()
                .map(|part| match part {
                    Part::Impl { ty, of_trait, bare } => Part::Impl {
                        ty: last(ty),
                        of_trait: of_trait.as_deref().map(last),
                        bare: *bare,
                    },
                    _ => part.clone(),
                })
                .collect(),
            item: self.item.clone(),
        }
    }

    /// The item of a trait that this is: `<L as T>::go` is `T::go` when no impl has a `go` of its own.
    pub fn provided(&self) -> Option<Self> {
        match (self.way.as_slice(), &self.item) {
            (
                [
                    Part::Impl {
                        of_trait: Some(of_trait),
                        bare: false,
                        ..
                    },
                ],
                Item::Named(name),
            ) => Some(Self {
                raw: self.raw.clone(),
                way: of_trait
                    .iter()
                    .map(|segment| Part::Named(segment.clone()))
                    .collect(),
                item: Item::Named(name.clone()),
            }),
            _ => None,
        }
    }

    /// For the report: the name without the arguments of generics, as [`Self::parse`] reads it.
    pub fn short(&self) -> String {
        let mut text = String::new();
        for part in &self.way {
            match part {
                Part::Named(name) => {
                    text.push_str(name);
                    text.push_str("::");
                }
                Part::Closure(number) => {
                    text.push_str(&format!("{{closure#{number}}}::"));
                }
                Part::Const(number) => {
                    text.push_str(&format!("{{constant#{number}}}::"));
                }
                Part::Impl { ty, of_trait, bare } => {
                    text.push('<');
                    if *bare {
                        text.push_str("impl ");
                    }
                    if let Some(of_trait) = of_trait {
                        if *bare {
                            text.push_str(&of_trait.join("::"));
                            text.push_str(" for ");
                        }
                    }
                    text.push_str(&ty.join("::"));
                    if let Some(of_trait) = of_trait
                        && !*bare
                    {
                        text.push_str(" as ");
                        text.push_str(&of_trait.join("::"));
                    }
                    text.push_str(">::");
                }
                Part::Unknown => text.push_str("?::"),
            }
        }
        match &self.item {
            Item::Named(name) => text.push_str(name),
            Item::Closure(number) => text.push_str(&format!("{{closure#{number}}}")),
        }
        text
    }
}

/// How a piece of ploke is named, in the form of rustc. [`Function::is`] compares with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub function: Function,
    /// For a closure: which one of the code around it, as [`Function::closure_numbers`] counts.
    pub closure: Option<Closure>,
}

impl Key {
    /// From the path of a piece of ploke, `app::start::inner`, `<app::L as app::T>::go`, `app::T::go` or `app::start::{closure}`.
    /// `root` is the package that rustc compiled, which it leaves out of its names.
    pub fn of(path: &str, root: &str, closure: Option<Closure>) -> Result<Self, String> {
        let path = without_root(path, root);
        let is_closure = path.ends_with("::{closure}");
        let path = path.trim_end_matches("::{closure}");
        let mut function = Function::parse(path)?;
        if is_closure {
            let Item::Named(owner) = function.item else {
                return Err(format!("`{path}`: a closure without code around it"));
            };
            function.way.push(Part::Named(owner));
            function.item = Item::Closure(closure.as_ref().map_or(0, |closure| closure.own));
        }
        Ok(Self {
            function: function.normal(),
            closure,
        })
    }
}

/// The path without the package that rustc compiled, where it starts the path, the type of an impl or its trait.
fn without_root(path: &str, root: &str) -> String {
    fn without<'a>(part: &'a str, root: &str) -> &'a str {
        part.strip_prefix(&format!("{root}::")).unwrap_or(part)
    }
    match path.strip_prefix('<') {
        Some(inside) => match inside.split_once(" as ") {
            Some((ty, of_trait)) => {
                format!("<{} as {}", without(ty, root), without(of_trait, root))
            }
            None => format!("<{}", without(inside, root)),
        },
        None => without(path, root).to_string(),
    }
}

/// A closure of a piece, by the numbers that it can have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closure {
    /// Those of the closures around it, from the outside.
    pub around: Vec<u32>,
    /// Its own number, or the first one that it can have.
    pub own: u32,
    /// It can have each number from `own` on, and can also stand in one of those.
    pub has_more: bool,
}

impl Closure {
    /// `numbers`: of a closure as rustc names it, from the outside.
    pub fn can_be(&self, numbers: &[u32]) -> bool {
        let own = numbers.strip_prefix(&self.around[..]);
        own.is_some_and(|own| match self.has_more {
            true => own.first().is_some_and(|first| *first >= self.own),
            false => own == [self.own],
        })
    }
}

/// Whether two ways are the same. `?` in the way of ploke stands for an impl whose header it does not know, and is any impl.
/// The type and the trait of an impl are compared by [`same_name`]: `V<u16>` and `V<u8>` are two impls.
fn same_way(a: &[Part], b: &[Part], strict: bool) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| match (a, b) {
            (
                Part::Impl { ty, of_trait, .. },
                Part::Impl {
                    ty: ty_b,
                    of_trait: of_trait_b,
                    ..
                },
            ) => {
                same_name(
                    ty.last().map(String::as_str),
                    ty_b.last().map(String::as_str),
                    false,
                ) && same_name(
                    of_trait
                        .as_ref()
                        .and_then(|path| path.last())
                        .map(String::as_str),
                    of_trait_b
                        .as_ref()
                        .and_then(|path| path.last())
                        .map(String::as_str),
                    strict,
                )
            }
            // A type in the way: `W::<L>::go` is `W::go`, and the path of ploke writes the parameters of the type, `W<u8>`.
            (Part::Named(a), Part::Named(b)) => {
                same_name(Some(a.as_str()), Some(b.as_str()), false)
            }
            _ => a == b || matches!(b, Part::Unknown) && matches!(a, Part::Impl { .. }),
        })
}

/// Two names of a type or a trait, each with the arguments of its generic when they are written: the same when the names
/// are, and the arguments too when both write them. The path of ploke does not always have them (`impl T for ext::L<u16>`
/// is `<app::L as T>::go`), and rustc always has. Strictly, both have to write them: for an impl inside of code, a piece of
/// ploke that writes none can be another impl.
fn same_name(a: Option<&str>, b: Option<&str>, strict: bool) -> bool {
    /// The name, and what stands in `<..>` after it.
    fn name_args(name: &str) -> (&str, Option<&str>) {
        name.split_once('<')
            .map_or((name, None), |(name, args)| (name, Some(args)))
    }
    match (a, b) {
        (Some(a), Some(b)) => {
            let (name_a, args_a) = name_args(a);
            let (name_b, args_b) = name_args(b);
            name_a == name_b
                && match (args_a, args_b) {
                    (Some(a), Some(b)) => a == b,
                    (None, None) => true,
                    _ => !strict,
                }
        }
        (None, None) => true,
        _ => false,
    }
}

/// `a::b::<T>::c` into `a`, `b`, `c`. The arguments of a generic are left out. `<..>` that stands as a part of its own, an
/// impl, becomes `|impl ..` or `|Type<..> as Trait<..>`, and `{closure#0}` becomes `|closure#0`.
fn split_path(path: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut now = String::new();
    let bytes: Vec<char> = path.chars().collect();
    // Inside `<..>`, and whether that `<..>` is a part of its own and not the arguments of the part before it.
    let (mut depth, mut own) = (0usize, false);
    let mut at = 0;
    while at < bytes.len() {
        let c = bytes[at];
        if depth > 0 {
            // What an own part says is kept, with the arguments of the generic of its type or its trait (`V<u16>`, which tells
            // two impls apart), and not those that are nested deeper.
            let keep = own && (depth == 1 || depth == 2 && c != '<');
            match c {
                '<' => depth += 1,
                '>' if bytes[at - 1] != '-' => {
                    depth -= 1;
                    if depth == 0 && own {
                        own = false;
                        at += 1;
                        continue;
                    }
                }
                _ => {}
            }
            if keep {
                now.push(c);
            }
            at += 1;
            continue;
        }
        match c {
            // A `<..>` after `::` is a part of its own when it is an impl, `<impl L>` or `<L as T>`; any other is what a generic
            // is given, `g::<L>`, and is left out with the rest.
            '<' => {
                depth = 1;
                own = now.is_empty() && is_impl(&bytes[at + 1..]);
                if own {
                    now.push('|');
                }
                at += 1;
                continue;
            }
            '{' => {
                let end = bytes[at..]
                    .iter()
                    .position(|c| *c == '}')
                    .map_or(bytes.len(), |end| at + end);
                now.push('|');
                now.extend(&bytes[at + 1..end]);
                at = end + 1;
                continue;
            }
            // What a generic was given, `W::<L>::go`, is left out, and makes no part of its own.
            ':' if !own && bytes.get(at + 1) == Some(&':') => {
                if !now.is_empty() {
                    segments.push(std::mem::take(&mut now));
                }
                at += 2;
                continue;
            }
            _ => {}
        }
        now.push(c);
        at += 1;
    }
    if !now.is_empty() || segments.is_empty() {
        segments.push(now);
    }
    segments
}

/// Whether the inside of a `<..>`, up to its `>`, is an impl: `impl ..` or `.. as ..` outside of the `<..>` in it.
fn is_impl(inside: &[char]) -> bool {
    if inside.starts_with(&['i', 'm', 'p', 'l', ' ']) {
        return true;
    }
    let mut depth = 0usize;
    let mut at = 0;
    while at < inside.len() {
        let c = inside[at];
        if c == '<' {
            depth += 1;
        } else if c == '>' && at > 0 && inside[at - 1] != '-' {
            match depth {
                0 => return false,
                _ => depth -= 1,
            }
        } else if depth == 0 && inside[at..].starts_with(&[' ', 'a', 's', ' ']) {
            return true;
        }
        at += 1;
    }
    false
}

/// A part of the way from a segment of [`split_path`].
fn part(segment: &str) -> Result<Part, String> {
    let Some(inner) = segment.strip_prefix('|') else {
        return Ok(Part::Named(segment.to_string()));
    };
    match inner.strip_prefix("impl ") {
        Some(around) => {
            let (of_trait, ty) = around
                .rsplit_once(" for ")
                .map_or((None, around), |(of, ty)| (Some(of), ty));
            Ok(Part::Impl {
                ty: type_path(ty),
                of_trait: of_trait.map(type_path),
                bare: true,
            })
        }
        None => match at_depth_zero(inner, " as ") {
            Some(at) => Ok(Part::Impl {
                ty: type_path(&inner[..at]),
                of_trait: Some(type_path(&inner[at + " as ".len()..])),
                bare: false,
            }),
            None => match inner.strip_prefix("closure#") {
                Some(number) => number
                    .parse()
                    .map(Part::Closure)
                    .map_err(|_| format!("`{inner}`: not a number of a closure")),
                None => match inner.strip_prefix("constant#") {
                    Some(number) => number
                        .parse()
                        .map(Part::Const)
                        .map_err(|_| format!("`{inner}`: not a number of a constant")),
                    None => Err(format!("`{inner}`: a type without what it is to")),
                },
            },
        },
    }
}

/// The segments of a type or trait, without what says how it is taken (`&mut L` is `L`), and with the arguments of the last
/// name (`V<u16>`), which tell two impls of one trait apart when both sides write them.
fn type_path(path: &str) -> Vec<String> {
    let path = path
        .trim()
        .trim_start_matches('&')
        .trim_start_matches("mut ")
        .trim_start_matches("dyn ")
        .trim_start_matches('{')
        .trim_start_matches("closure@")
        .replace(' ', "");
    // A lifetime is no part of the type here: rustc writes `&'static T` and the path of ploke `&'staticT`.
    let path = path.trim_start_matches("'static").trim_start_matches("'_");
    let args = path.find('<').map(|at| &path[at..]).unwrap_or_default();
    let names = path.find('<').map_or(path, |at| &path[..at]);
    let mut way: Vec<String> = split_path(names)
        .into_iter()
        .filter(|segment| !segment.is_empty())
        .collect();
    if !args.is_empty()
        && let Some(last) = way.last_mut()
    {
        last.push_str(args);
    }
    way
}

/// Where `what` stands in `text` outside of `<..>`.
fn at_depth_zero(text: &str, what: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut at = 0;
    let bytes: Vec<char> = text.chars().collect();
    while at < bytes.len() {
        match bytes[at] {
            '<' => depth += 1,
            '>' if at > 0 && bytes[at - 1] == '-' => {}
            '>' if depth > 0 => depth -= 1,
            _ if depth == 0 && text[at..].starts_with(what) => return Some(at),
            _ => {}
        }
        at += 1;
    }
    None
}

/// What a gap on the way leaves open. Each says what it can hide; who makes a gap decides which, and a new one does not
/// compile until [`Scope::hides`] decides for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// Anything: a macro that is not expanded, code that was not read, `unsafe`, what the caller hands over, a value that
    /// holds a function.
    Anything,
    /// A function called so: `x.name()`, or a name that the graph could not follow. It hides what is made inside that name
    /// too.
    Named(String),
    /// The method behind an operator, behind `x[i]`, or behind a comparison.
    Operators,
    Deref,
    Drop,
    /// What a derive of `std` makes.
    Derived,
    /// The methods of our impls, which code of `std` or of a package that was not read can call back, and a call on a `dyn`,
    /// which names no method.
    Impls,
    /// Nothing beyond what is reached.
    Nothing,
}

/// The methods behind the operators and `x[i]`, and those of comparing, which an operator can run.
const OPERATORS: &[&str] = &[
    "add",
    "sub",
    "mul",
    "div",
    "rem",
    "neg",
    "not",
    "bitand",
    "bitor",
    "bitxor",
    "shl",
    "shr",
    "add_assign",
    "sub_assign",
    "mul_assign",
    "div_assign",
    "rem_assign",
    "bitand_assign",
    "bitor_assign",
    "bitxor_assign",
    "shl_assign",
    "shr_assign",
    "index",
    "index_mut",
    "eq",
    "ne",
    "lt",
    "le",
    "gt",
    "ge",
    "partial_cmp",
    "cmp",
    "deref",
    "deref_mut",
];

/// What a derive of `std` makes: `Clone`, `PartialEq`, `Eq`, `PartialOrd`, `Ord`, `Hash`, `Debug` and `Default`.
const DERIVED: &[&str] = &[
    "clone",
    "eq",
    "ne",
    "partial_cmp",
    "lt",
    "le",
    "gt",
    "ge",
    "cmp",
    "hash",
    "fmt",
    "default",
];

impl Scope {
    /// Whether what this leaves open can be the function. A closure runs only where [`Scope::Anything`] is open.
    pub fn hides(&self, function: &Function) -> bool {
        let Item::Named(name) = &function.item else {
            return self == &Scope::Anything;
        };
        let is_impl = function
            .way
            .iter()
            .any(|part| matches!(part, Part::Impl { .. }));
        match self {
            Scope::Anything => true,
            // Also what is made inside the name: `X::__rust_std_internal_init_fn` is made where `X` is.
            Scope::Named(named) => {
                name == named
                    || function
                        .way
                        .iter()
                        .any(|part| part == &Part::Named(named.clone()))
            }
            Scope::Operators => OPERATORS.contains(&name.as_str()),
            Scope::Deref => name == "deref",
            Scope::Drop => name == "drop",
            Scope::Derived => DERIVED.contains(&name.as_str()) && is_impl,
            Scope::Impls => is_impl,
            Scope::Nothing => false,
        }
    }
}

/// A piece of code as the judge sees it. The steps and the gaps are those of all the code that the piece can run.
#[derive(Debug, Clone)]
pub struct Node<'a> {
    pub path: &'a str,
    /// The package whose code it is.
    pub package: &'a str,
    /// Whether rustc lists it as a function: it lists no constant, no static and no foreign function.
    pub is_code: bool,
    /// How it is named as rustc names it, if the path can be read.
    pub key: Option<Key>,
    /// What it leaves open, and the text of it for the report.
    pub gaps: Vec<(Scope, String)>,
    /// To which piece, by its number, and whether that step is certain.
    pub steps: Vec<(usize, bool)>,
}

/// What the judge says of one program.
#[derive(Debug, Default)]
pub struct Judged {
    /// How many of the functions of rustc are pieces that `start` reaches.
    pub found: usize,
    /// Not reached, and a gap on the way can hide it: the function, the piece with the gap, and the text of the gap.
    pub open: Vec<(String, usize, String)>,
    pub missed: Vec<String>,
    /// Of the open and the missed ones, the names that no piece has: the function, and whether a gap hides it.
    pub unmatched: Vec<(String, bool)>,
    /// Pieces of the compiled package that `start` reaches and rustc does not run: the path, and whether by a certain step.
    pub not_run: Vec<(String, bool)>,
}

impl Judged {
    /// One line.
    pub fn line(&self) -> String {
        let mut text = format!(
            "ran {}: found {}, open {}, missed {}",
            self.found + self.open.len() + self.missed.len(),
            self.found,
            self.open.len(),
            self.missed.len()
        );
        if !self.unmatched.is_empty() {
            text.push_str(&format!(", not matched {}", self.unmatched.len()));
        }
        if !self.not_run.is_empty() {
            let certain = self.not_run.iter().filter(|(_, certain)| *certain).count();
            text.push_str(&format!(
                "; not run {} (certain {certain})",
                self.not_run.len()
            ));
        }
        text
    }

    /// What is a finding: the gaps, the misses, the names that no piece has, and what ploke reaches and rustc does not run.
    pub fn findings(&self, nodes: &[Node]) -> Vec<String> {
        let mut all = Vec::new();
        for (function, at, gap) in &self.open {
            all.push(format!("open {function}: {gap} in {}", nodes[*at].path));
        }
        for function in &self.missed {
            all.push(format!("MISSED {function}"));
        }
        for (function, open) in &self.unmatched {
            all.push(format!(
                "not matched {function} ({})",
                if *open { "open" } else { "no gap" }
            ));
        }
        for (path, certain) in &self.not_run {
            all.push(format!(
                "not run {path}{}",
                if *certain { " (certain)" } else { "" }
            ));
        }
        all
    }
}

/// Judges one program: `ran` is what rustc compiles into it, of the program's own packages, and `nodes[start]` is `start`.
/// `root` is the package whose name rustc leaves out.
///
/// What is not reached and is hidden by a gap hides in turn all that it reaches: when ploke does not follow a call, it does
/// not follow what the callee runs either. So a piece that no step reaches is hidden when a gap on the way can hide it, and
/// what it steps to is hidden from there. The gap that is told is the one on the way that started the chain.
pub fn judge(nodes: &[Node], start: usize, ran: &[Function], root: &str) -> Judged {
    let reached = reach(nodes, start, false);
    let certain = reach(nodes, start, true);
    // What each function of rustc can be, by the pieces.
    let hits_of: Vec<Vec<usize>> = ran.iter().map(|entry| hits(nodes, entry)).collect();
    let run: BTreeSet<usize> = hits_of.iter().flatten().copied().collect();
    // A gap that hides a function of which no piece has the code hides what that runs too, and that is anything: the code is
    // not here.
    let wild = wild_gaps(nodes, (&reached, &certain), ran, &hits_of);
    let mut hidden = HiddenAll::all(nodes, &reached, &wild);
    // The same of a gap by name that hides nothing rustc runs: what ran under that name is not here either.
    let doubtful = hidden.doubtful(nodes, &run);
    if !doubtful.is_empty() {
        let wild: BTreeSet<_> = wild.union(&doubtful).copied().collect();
        hidden = HiddenAll::all(nodes, &reached, &wild);
    }
    let mut judged = Judged::default();
    for (entry, hits) in ran.iter().zip(&hits_of) {
        let short = entry.short();
        let function = entry.normal();
        match hits
            .iter()
            .copied()
            .find(|number| reached.contains_key(number))
        {
            Some(_) => judged.found += 1,
            None => {
                // What a gap on the way hides, and that reaches it: the gap that started the way, and how far it is.
                let by_hidden = hits
                    .iter()
                    .filter_map(|number| hidden.by_piece.get(number).cloned())
                    .min_by_key(|hidden| hidden.away);
                let by_name = hidden
                    .gaps(nodes, &reached)
                    .find(|(_, scope, _)| scope.hides(&function))
                    .map(|(at, _, gap)| Hidden {
                        away: 0,
                        at,
                        number: 0,
                        gap: gap.to_string(),
                    });
                match by_hidden.or(by_name) {
                    Some(Hidden { at, gap, .. }) => {
                        judged.open.push((short.clone(), at, gap));
                        if hits.is_empty() {
                            judged.unmatched.push((short, true));
                        }
                    }
                    // A function without a piece is not a miss: nothing says ploke is wrong, it may be code that is not here.
                    None if hits.is_empty() => judged.unmatched.push((short, false)),
                    None => judged.missed.push(short.clone()),
                }
            }
        }
    }
    judged.not_run = reached
        .into_keys()
        .filter(|number| nodes[*number].is_code && nodes[*number].package == root)
        .filter(|number| !run.contains(number))
        .map(|number| {
            (
                nodes[number].path.to_string(),
                certain.contains_key(&number),
            )
        })
        .collect();
    judged
}

/// The pieces that can be the function of rustc: those whose key it is, or else, for a method of a trait that the impl does
/// not override, the item of the trait ([`Function::provided`]).
fn hits(nodes: &[Node], entry: &Function) -> Vec<usize> {
    let function = entry.normal();
    let is_key = |key: &Key| function.is(key);
    let mut hits = positions(nodes, |node| node.key.as_ref().is_some_and(is_key));
    if hits.is_empty()
        && let Some(provided) = function.provided()
    {
        let provided = provided.normal();
        hits.extend(positions(nodes, |node| {
            node.key.as_ref().is_some_and(|key| provided.is(key))
        }));
    }
    hits
}

/// The gaps on the way that hide a function of rustc of which no piece has the code: the piece and the number of the gap in
/// it. What the function runs is not here then, and can be anything. That is so when no piece is named like the function. It is
/// so also when the only pieces so named run nothing: a leaf without a gap is code that was read and calls nothing, and what
/// rustc runs is not that, when a macro is open near the leaf, which can have made the function in the impl or the trait around
/// it ([`is_near`]), or when rustc writes the function as an impl inside of code, whose code is never beside the type. A leaf
/// with neither is taken for what runs, and the function is open by its name only. A leaf that is reached only as one of
/// several that can run is no better known than one that is not reached.
fn wild_gaps(
    nodes: &[Node],
    (reached, certain): (&BTreeMap<usize, usize>, &BTreeMap<usize, usize>),
    ran: &[Function],
    hits_of: &[Vec<usize>],
) -> BTreeSet<(usize, usize)> {
    let mut wild = BTreeSet::new();
    let mut way: Vec<_> = reached
        .iter()
        .map(|(piece, away)| (*piece, *away))
        .collect();
    way.sort_by_key(|(_, away)| *away);
    let runs_nothing =
        |number: usize| nodes[number].steps.is_empty() && nodes[number].gaps.is_empty();
    let macro_near = |number: usize| {
        let Some(key) = &nodes[number].key else {
            return false;
        };
        nodes.iter().enumerate().any(|(other, node)| {
            other != number
                && node.gaps.iter().any(|(scope, _)| scope == &Scope::Anything)
                && node
                    .key
                    .as_ref()
                    .is_some_and(|other| is_near(&key.function, &other.function))
        })
    };
    for (entry, hits) in ran.iter().zip(hits_of) {
        let function = entry.normal();
        let is_known = |number: usize| certain.contains_key(&number) || !runs_nothing(number);
        // The code of a function that rustc writes as an impl inside of code is not beside the type, so a leaf there with
        // the same name is not what runs.
        let in_code = function.way.len() > 1
            && matches!(function.way.last(), Some(Part::Impl { bare: true, .. }));
        let unknown = match hits.first() {
            None => true,
            Some(_) => {
                !hits.iter().copied().any(is_known)
                    && (in_code || hits.iter().copied().any(macro_near))
            }
        };
        if !unknown {
            continue;
        }
        for (piece, _) in &way {
            if let Some(number) = nodes[*piece]
                .gaps
                .iter()
                .position(|(scope, _)| scope.hides(&function))
            {
                wild.insert((*piece, number));
                break;
            }
        }
    }
    wild
}

/// A piece that no step reaches and a gap can hide: how far from `start` the way to it is, and the gap on the way that
/// started it.
#[derive(Debug, Clone)]
struct Hidden {
    away: usize,
    at: usize,
    /// The number of the gap in the piece `at`.
    number: usize,
    gap: String,
}

/// The pieces that no step reaches and a gap on the way can hide.
#[derive(Debug, Default)]
struct HiddenAll {
    by_piece: BTreeMap<usize, Hidden>,
}

impl HiddenAll {
    fn all(
        nodes: &[Node],
        reached: &BTreeMap<usize, usize>,
        wild: &BTreeSet<(usize, usize)>,
    ) -> Self {
        let mut hidden = Self::default();
        let mut todo: Vec<usize> = reached.keys().copied().collect();
        while let Some(piece) = todo.pop() {
            let own = hidden.by_piece.get(&piece).cloned();
            let away = own.as_ref().map_or(0, |hidden| hidden.away);
            let root = own
                .as_ref()
                .map(|hidden| (hidden.at, hidden.number, hidden.gap.clone()));
            for (own, (scope, text)) in nodes[piece].gaps.iter().enumerate() {
                // A gap of a piece that was reached is the start of a way; one of a hidden piece goes on with its start.
                let (at, number, gap) = root.clone().unwrap_or((piece, own, text.clone()));
                let anything = Scope::Anything;
                let scope = if wild.contains(&(piece, own)) {
                    &anything
                } else {
                    scope
                };
                for (other, node) in nodes.iter().enumerate() {
                    let Some(key) = &node.key else { continue };
                    if !reached.contains_key(&other)
                        && !hidden.by_piece.contains_key(&other)
                        && scope.hides(&key.function)
                    {
                        hidden.by_piece.insert(
                            other,
                            Hidden {
                                away: away + 1,
                                at,
                                number,
                                gap: gap.clone(),
                            },
                        );
                        todo.push(other);
                    }
                }
            }
            if let Some((at, number, gap)) = root {
                for (to, _) in &nodes[piece].steps {
                    if !reached.contains_key(to) && !hidden.by_piece.contains_key(to) {
                        hidden.by_piece.insert(
                            *to,
                            Hidden {
                                away: away + 1,
                                at,
                                number,
                                gap: gap.clone(),
                            },
                        );
                        todo.push(*to);
                    }
                }
            }
        }
        hidden
    }

    /// The gaps by name that hide pieces of which rustc runs none, with what they lead to: the piece and the number of the
    /// gap. The name matched something that did not run, so what ran under that name is not here, and can be anything.
    fn doubtful(&self, nodes: &[Node], run: &BTreeSet<usize>) -> BTreeSet<(usize, usize)> {
        let mut roots: BTreeMap<(usize, usize), (usize, bool)> = BTreeMap::new();
        for (piece, hidden) in &self.by_piece {
            let root = roots
                .entry((hidden.at, hidden.number))
                .or_insert((0, false));
            root.0 += 1;
            root.1 |= run.contains(piece);
        }
        roots
            .into_iter()
            .filter(|((at, number), (hidden, run))| {
                *hidden > 0 && !run && matches!(nodes[*at].gaps[*number].0, Scope::Named(_))
            })
            .map(|(root, _)| root)
            .collect()
    }

    /// The gaps on the way: those of the pieces that are reached first and nearest first, then those of the hidden ones.
    fn gaps<'a>(
        &'a self,
        nodes: &'a [Node],
        reached: &'a BTreeMap<usize, usize>,
    ) -> impl Iterator<Item = (usize, &'a Scope, &'a str)> + 'a {
        let mut way: Vec<(usize, usize)> = reached
            .iter()
            .map(|(piece, away)| (*piece, *away))
            .collect();
        way.extend(
            self.by_piece
                .iter()
                .map(|(piece, hidden)| (*piece, hidden.away)),
        );
        way.sort_by_key(|(_, away)| *away);
        way.into_iter().flat_map(|(piece, _)| {
            nodes[piece]
                .gaps
                .iter()
                .map(move |(scope, text)| (piece, scope, text.as_str()))
        })
    }
}

/// Whether two pieces are near each other: methods of one impl, of impls for one type or of one trait, or an item of the trait
/// or type that the other implements.
fn is_near(a: &Function, b: &Function) -> bool {
    /// The type and the trait of its impl, or its one name when its way is one word.
    fn owner(function: &Function) -> Option<(&[String], Option<&[String]>)> {
        if let Some(part) = function
            .way
            .iter()
            .find(|part| matches!(part, Part::Impl { .. }))
        {
            let Part::Impl { ty, of_trait, .. } = part else {
                unreachable!()
            };
            return Some((ty, of_trait.as_deref()));
        }
        match function.way.as_slice() {
            [Part::Named(name)] => Some((std::slice::from_ref(name), None)),
            _ => None,
        }
    }
    match (owner(a), owner(b)) {
        (Some((ty_a, trait_a)), Some((ty_b, trait_b))) => {
            ty_a == ty_b || trait_a.is_some() && trait_a == trait_b
        }
        _ => false,
    }
}

/// The numbers of the elements that `is` accepts.
fn positions<T>(all: &[T], is: impl Fn(&T) -> bool) -> Vec<usize> {
    all.iter()
        .enumerate()
        .filter(|(_, one)| is(one))
        .map(|(number, _)| number)
        .collect()
}

/// The pieces that `from` reaches, itself included, with how many steps away: by all steps, or by those that are certain only.
fn reach(nodes: &[Node], from: usize, only_sure: bool) -> BTreeMap<usize, usize> {
    let mut seen = BTreeMap::from([(from, 0)]);
    let mut todo = vec![from];
    while let Some(piece) = todo.pop() {
        let away = seen[&piece];
        for (to, is_sure) in &nodes[piece].steps {
            if (*is_sure || !only_sure) && !seen.contains_key(to) {
                seen.insert(*to, away + 1);
                todo.push(*to);
            }
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(path: &str) -> (Vec<Part>, Item) {
        let function = Function::parse(path).expect("a function");
        (function.way, function.item)
    }

    #[test]
    fn the_length_of_an_array_does_not_end_a_name() {
        let text = "a\tdoor\t<[Lamp; 2] as Drop>::drop; go::<[[u8; 2]; 3]>; door\nb\t-\t\n";
        let all = Ran::read(text).expect("two lines");
        let raw = |ran: &Ran| -> Vec<String> {
            ran.functions.iter().map(|one| one.raw.clone()).collect()
        };
        assert_eq!(
            raw(&all[0]),
            ["<[Lamp; 2] as Drop>::drop", "go::<[[u8; 2]; 3]>", "door"]
        );
        assert_eq!(raw(&all[1]), Vec::<String>::new());
    }

    #[test]
    fn a_length_does_not_end_a_function() {
        let listed = "<[u8; 3] as Shape>::area; door; <(W<N>, [[u8; 2]; 3]) as Shape>::area";
        let found = [
            "<[u8; 3] as Shape>::area",
            "door",
            "<(W<N>, [[u8; 2]; 3]) as Shape>::area",
        ];
        assert_eq!(names_of(listed), found);
        assert!(names_of("").is_empty());
    }

    #[test]
    fn the_forms_of_rustc() {
        assert_eq!(parts("start"), (vec![], Item::Named("start".into())));
        assert_eq!(
            parts("m::start"),
            (vec![Part::Named("m".into())], Item::Named("start".into()))
        );
        assert_eq!(
            parts("start::inner"),
            (
                vec![Part::Named("start".into())],
                Item::Named("inner".into())
            )
        );
        assert_eq!(parts("g::<L>"), (vec![], Item::Named("g".into())));
        assert_eq!(
            parts("W::<L>::go"),
            (vec![Part::Named("W".into())], Item::Named("go".into()))
        );
        assert_eq!(
            parts("<L as Sum>::sum::<L>"),
            (
                vec![Part::Impl {
                    ty: vec!["L".into()],
                    of_trait: Some(vec!["Sum".into()]),
                    bare: false
                }],
                Item::Named("sum".into())
            )
        );
        assert_eq!(
            parts("start::<hide::I>"),
            (vec![], Item::Named("start".into()))
        );
        assert_eq!(
            parts("start::{closure#0}"),
            (vec![Part::Named("start".into())], Item::Closure(0))
        );
        assert_eq!(
            parts("start::{closure#0}::{closure#0}"),
            (
                vec![Part::Named("start".into()), Part::Closure(0)],
                Item::Closure(0)
            )
        );
        assert_eq!(
            parts("X::{constant#0}::{closure#1}::{closure#0}"),
            (
                vec![Part::Named("X".into()), Part::Const(0), Part::Closure(1)],
                Item::Closure(0)
            )
        );
        assert_eq!(
            parts("start::A::__rust_std_internal_init_fn"),
            (
                vec![Part::Named("start".into()), Part::Named("A".into())],
                Item::Named("__rust_std_internal_init_fn".into())
            )
        );
        assert_eq!(
            parts("start::S::go"),
            (
                vec![Part::Named("start".into()), Part::Named("S".into())],
                Item::Named("go".into())
            )
        );
    }

    #[test]
    fn impls_and_traits() {
        assert_eq!(
            parts("<L as T>::go"),
            (
                vec![Part::Impl {
                    ty: vec!["L".into()],
                    of_trait: Some(vec!["T".into()]),
                    bare: false
                }],
                Item::Named("go".into())
            )
        );
        assert_eq!(
            parts("<L<u16> as T>::go"),
            (
                vec![Part::Impl {
                    ty: vec!["L<u16>".into()],
                    of_trait: Some(vec!["T".into()]),
                    bare: false
                }],
                Item::Named("go".into())
            )
        );
        assert_eq!(
            parts("<L<std::string::String> as T>::go"),
            (
                vec![Part::Impl {
                    ty: vec!["L<std::string::String>".into()],
                    of_trait: Some(vec!["T".into()]),
                    bare: false
                }],
                Item::Named("go".into())
            )
        );
        assert_eq!(
            parts("<G as std::ops::Drop>::drop"),
            (
                vec![Part::Impl {
                    ty: vec!["G".into()],
                    of_trait: Some(vec!["std".into(), "ops".into(), "Drop".into()]),
                    bare: false
                }],
                Item::Named("drop".into())
            )
        );
        assert_eq!(
            parts("<L as std::ops::Index<u8>>::index"),
            (
                vec![Part::Impl {
                    ty: vec!["L".into()],
                    of_trait: Some(vec!["std".into(), "ops".into(), "Index<u8>".into()]),
                    bare: false
                }],
                Item::Named("index".into())
            )
        );
        assert_eq!(
            parts("<ext::L as G>::go"),
            (
                vec![Part::Impl {
                    ty: vec!["ext".into(), "L".into()],
                    of_trait: Some(vec!["G".into()]),
                    bare: false
                }],
                Item::Named("go".into())
            )
        );
        assert_eq!(
            parts("hide::<impl L>::go"),
            (
                vec![
                    Part::Named("hide".into()),
                    Part::Impl {
                        ty: vec!["L".into()],
                        of_trait: None,
                        bare: true
                    }
                ],
                Item::Named("go".into())
            )
        );
        assert_eq!(
            parts("hide::<impl H for L>::hi"),
            (
                vec![
                    Part::Named("hide".into()),
                    Part::Impl {
                        ty: vec!["L".into()],
                        of_trait: Some(vec!["H".into()]),
                        bare: false
                    }
                ],
                Item::Named("hi".into())
            )
        );
        assert_eq!(
            parts("hide::<impl std::ops::Add<L> for u8>::add"),
            (
                vec![
                    Part::Named("hide".into()),
                    Part::Impl {
                        ty: vec!["u8".into()],
                        of_trait: Some(vec!["std".into(), "ops".into(), "Add<L>".into()]),
                        bare: false
                    }
                ],
                Item::Named("add".into())
            )
        );
        assert_eq!(
            parts("hide::<impl V<u16> for L>::go"),
            (
                vec![
                    Part::Named("hide".into()),
                    Part::Impl {
                        ty: vec!["L".into()],
                        of_trait: Some(vec!["V<u16>".into()]),
                        bare: false
                    }
                ],
                Item::Named("go".into())
            )
        );
        assert_eq!(
            parts("A::0::{constant#0}::<impl L>::go"),
            (
                vec![
                    Part::Named("A".into()),
                    Part::Named("0".into()),
                    Part::Const(0),
                    Part::Impl {
                        ty: vec!["L".into()],
                        of_trait: None,
                        bare: true
                    }
                ],
                Item::Named("go".into())
            )
        );
        assert_eq!(
            parts("hide::{closure#0}::<impl L>::go"),
            (
                vec![
                    Part::Named("hide".into()),
                    Part::Closure(0),
                    Part::Impl {
                        ty: vec!["L".into()],
                        of_trait: None,
                        bare: true
                    }
                ],
                Item::Named("go".into())
            )
        );
        assert_eq!(
            parts("<L as Sum>::sum::<L>"),
            (
                vec![Part::Impl {
                    ty: vec!["L".into()],
                    of_trait: Some(vec!["Sum".into()]),
                    bare: false
                }],
                Item::Named("sum".into())
            )
        );
    }

    /// Two impls of one trait are told apart by the arguments of their generic when both sides write them; the path of ploke
    /// does not always have them. And the whole way counts: an impl inside of code is not one beside its type.
    #[test]
    fn impls_by_their_arguments_and_their_place() {
        let key = |path: &str| Key::of(path, "app", None).expect("a path of ploke");
        let is = |ran: &str, path: &str| {
            Function::parse(ran)
                .expect("a name of rustc")
                .is(&key(path))
        };
        assert!(is("<L as V<u16>>::go", "<app::L as app::V<u16>>::go"));
        assert!(is("<L as V<u16>>::go", "<app::L as app::V>::go"));
        assert!(!is("<L as V<u16>>::go", "<app::L as app::V<u8>>::go"));
        assert!(is("<L<u16> as T>::go", "<app::L as app::T>::go"));
        assert!(!is("<L<u16> as T>::go", "<app::L<u8> as app::T>::go"));
        assert!(is("hide::<impl H for L>::hi", "<app::L as app::H>::hi"));
        assert!(is(
            "hide::<impl V<u16> for L>::go",
            "<app::L as app::V<u16>>::go"
        ));
        assert!(!is(
            "hide::<impl PartialEq<u8> for L>::eq",
            "<app::L as app::PartialEq>::eq"
        ));
        assert!(!is(
            "hide::<impl V<u16> for L>::go",
            "<app::L as app::V<u8>>::go"
        ));
        assert!(is(
            "hide::<impl V<u16> for L>::go",
            "app::hide::<impl V<u16> for L>::go"
        ));

        assert!(is("<impl L>::go", "app::L::go"));
        assert!(is("hide::<impl L>::go", "app::L::go"));
        assert!(is("A::{constant#0}::<impl L>::go", "app::L::go"));
        assert!(is("W::<L>::go", "app::W<u8>::go"));
        assert!(!is("W::<L>::go", "app::V<u8>::go"));
        assert!(is(
            "<&'static T as Give>::go",
            "<app::&'static T as app::Give>::go"
        ));
        assert!(is(
            "<&'static T as Give>::go",
            "<app::&'staticT as app::Give>::go"
        ));
    }

    /// A gap by name that hides nothing that rustc runs is doubtful: what ran under that name is not here, and can be
    /// anything. A gap that hides what rustc runs is what happened, and hides nothing more than its name.
    #[test]
    fn a_gap_by_name_that_hides_nothing_that_runs_is_doubtful() {
        // `start` calls `L::RUN()`, which ploke takes for the item of the trait, `C::RUN`, that holds `quiet`. rustc runs the
        // one of an impl inside of code, which holds `door`.
        let mut nodes = vec![
            node(
                "app::start",
                &[(Scope::Named("RUN".into()), "trait-item: L::RUN")],
                &[],
            ),
            node("app::C::RUN", &[], &[(0, true)]),
            node("app::quiet", &[], &[]),
            node("app::door", &[], &[]),
        ];
        nodes[1].steps = vec![(2, true)];
        let ran = |names: &[&str]| {
            names
                .iter()
                .map(|name| Function::parse(name).expect("a function"))
                .collect::<Vec<_>>()
        };
        let found = judge(&nodes, 0, &ran(&["door", "start"]), "app");
        assert!(found.missed.is_empty(), "{:?}", found.missed);
        assert_eq!(
            found.open,
            [("door".to_string(), 0, "trait-item: L::RUN".to_string())]
        );
        // rustc runs the `go` that the gap hides, an empty one: the gap is what happened, and `door` is missed.
        let nodes = vec![
            node(
                "app::start",
                &[(Scope::Named("go".into()), "trait-item: T::go")],
                &[],
            ),
            node("<app::L as app::T>::go", &[], &[]),
            node("app::door", &[], &[]),
        ];
        let found = judge(&nodes, 0, &ran(&["<L as T>::go", "door", "start"]), "app");
        assert_eq!(found.missed, ["door"]);
        assert_eq!(
            found.open,
            [(
                "<L as T>::go".to_string(),
                0,
                "trait-item: T::go".to_string()
            )]
        );
    }

    /// A piece of code with its gaps and its steps.
    fn node<'a>(path: &'a str, gaps: &[(Scope, &str)], steps: &[(usize, bool)]) -> Node<'a> {
        Node {
            path,
            package: "app",
            is_code: true,
            key: Key::of(path, "app", None).ok(),
            gaps: gaps
                .iter()
                .map(|(scope, text)| (scope.clone(), text.to_string()))
                .collect(),
            steps: steps.to_vec(),
        }
    }

    #[test]
    fn a_line_of_the_file() {
        let ran = Ran::read(
            "# a comment\ndirect\tdoor\tdoor; main; start\ncfg_off_statement\t-\tmain; start\n",
        )
        .expect("the lines");
        assert_eq!(ran.len(), 2);
        assert_eq!(ran[0].name, "direct");
        assert!(ran[0].door);
        assert_eq!(ran[0].functions.len(), 3);
        assert_eq!(ran[1].functions.len(), 2);
        assert!(!ran[1].door);
        let by_name = Ran::by_name(&ran);
        assert_eq!(by_name.get("direct"), Some(&true));
        assert_eq!(by_name.get("cfg_off_statement"), Some(&false));
        assert!(Ran::read("x\tnothing\tmain\n").is_err());
    }

    /// The closure of a piece by the numbers that it can have, as rustc counts them.
    #[test]
    fn closures_by_number() {
        let first = Closure {
            around: vec![],
            own: 0,
            has_more: false,
        };
        let from_two = Closure {
            around: vec![],
            own: 2,
            has_more: true,
        };
        let inner = Closure {
            around: vec![0],
            own: 1,
            has_more: false,
        };
        assert!(first.can_be(&[0]));
        assert!(!first.can_be(&[1]));
        assert!(!from_two.can_be(&[1]));
        assert!(from_two.can_be(&[2]));
        assert!(from_two.can_be(&[5]));
        assert!(!from_two.can_be(&[0, 2]));
        assert!(inner.can_be(&[0, 1]));
        assert!(!inner.can_be(&[1, 1]));
    }
}
