//! A type in a form that rustc's and ploke's can both be brought to.

use std::fmt;

use itertools::Itertools;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shape {
    /// `u8`, `std::vec::Vec<u8>`, `crate::a::Lamp`, `T`. A constant as an argument is one too.
    Named(String, Vec<Shape>),
    Reference(bool, Box<Shape>),
    Pointer(bool, Box<Shape>),
    Slice(Box<Shape>),
    Array(Box<Shape>, Box<Shape>),
    Tuple(Vec<Shape>),
    Function(Vec<Shape>, Box<Shape>),
    Never,
    /// The traits. What their associated types are is left out.
    Object(Vec<Shape>),
    /// `<T as Shape>::Unit`, with the arguments of the trait.
    Assoc(Box<Shape>, Box<Shape>, String),
    /// Something without a name in Rust, and the item that makes it.
    Hidden(Hidden, String),
    /// The type of a closure: how it can be called as rustc says it (`i8`, `i16`, `i32`), and the types of what it takes.
    Closure(Box<Shape>, Box<Shape>),
    /// That of an `async` block: what its code gives, and the types of what it takes.
    Async(Box<Shape>, Box<Shape>),
    /// A type of ploke that belongs to another package, whose path says only a name.
    Outside(String, Vec<Shape>),
    /// ploke does not know it.
    Hole,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hidden {
    /// An `async` closure.
    Closure,
    /// `impl Shape`
    Opaque,
    /// A function itself, before it becomes a pointer.
    Item,
}

impl Hidden {
    const ALL: [(Self, &str); 3] = [
        (Self::Closure, "closure"),
        (Self::Opaque, "impl"),
        (Self::Item, "item"),
    ];

    fn word(self) -> &'static str {
        let mut all = Self::ALL.iter();
        all.find(|(own, _)| *own == self).expect("all are listed").1
    }
}

/// How well a type of ploke fits the one of rustc. The worst part decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    Same,
    /// What ploke knows is right, and it has holes.
    Partly,
    /// ploke has the name of a type where rustc has what it stands for, or a path that cannot be compared.
    OtherName,
    Wrong,
}

impl fmt::Display for Shape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = |all: &[Shape]| all.iter().join(", ");
        let is_mut = |is_mut: &bool, other| if *is_mut { "mut " } else { other };
        match self {
            Self::Named(name, args) | Self::Outside(name, args) => match args.is_empty() {
                true => write!(f, "{name}"),
                false => write!(f, "{name}<{}>", list(args)),
            },
            Self::Reference(mutable, of) => write!(f, "&{}{of}", is_mut(mutable, "")),
            Self::Pointer(mutable, of) => write!(f, "*{}{of}", is_mut(mutable, "const ")),
            Self::Slice(of) => write!(f, "[{of}]"),
            Self::Array(of, length) => write!(f, "[{of}; {length}]"),
            Self::Tuple(all) if all.len() == 1 => write!(f, "({},)", all[0]),
            Self::Tuple(all) => write!(f, "({})", list(all)),
            Self::Function(params, output) => write!(f, "fn({}) -> {output}", list(params)),
            Self::Never => write!(f, "!"),
            Self::Object(all) => write!(f, "dyn [{}]", list(all)),
            Self::Assoc(of, of_trait, name) => write!(f, "<{of} as {of_trait}>::{name}"),
            Self::Hidden(kind, path) => write!(f, "{}@{path}", kind.word()),
            Self::Closure(kind, captures) => write!(f, "closure<{kind}, {captures}>"),
            Self::Async(output, captures) => write!(f, "async<{output}, {captures}>"),
            Self::Hole => write!(f, "_"),
        }
    }
}

/// The path in `DefId(2:54210 ~ core[699f]::option::Option)`.
fn path_of(id: &str) -> Option<String> {
    let (number, path) = id.split_once(" ~ ")?;
    let (package, rest) = path.split_once('[')?;
    let rest = rest.split_once(']')?.1;
    let is_own = number.trim_start_matches("DefId(").starts_with("0:");
    Some(format!("{}{rest}", if is_own { "crate" } else { package }))
}

struct Reader<'t> {
    text: &'t str,
}

impl<'t> Reader<'t> {
    fn eat(&mut self, start: &str) -> Option<()> {
        self.text = self.text.strip_prefix(start)?;
        Some(())
    }

    fn eats(&mut self, start: &str) -> bool {
        self.eat(start).is_some()
    }

    /// What stands before the bracket that closes the one which is open here. The bracket is taken, too.
    fn inside(&mut self) -> Option<&'t str> {
        let mut depth = 0;
        let mut before = ' ';
        let mut is_text = false;
        for (at, sign) in self.text.char_indices() {
            match sign {
                '"' if before != '\\' => is_text = !is_text,
                _ if is_text => {}
                '(' | '[' | '{' | '<' => depth += 1,
                '>' if before == '-' || before == '=' => {}
                ')' | ']' | '}' | '>' if depth == 0 => {
                    let inside = &self.text[..at];
                    self.text = &self.text[at + 1..];
                    return Some(inside);
                }
                ')' | ']' | '}' | '>' => depth -= 1,
                _ => {}
            }
            before = sign;
        }
        None
    }

    fn word(&mut self) -> &'t str {
        let is_part = |c: char| c.is_alphanumeric() || "_:#".contains(c);
        let mut end = 0;
        let mut depth = 0;
        for (at, sign) in self.text.char_indices() {
            // `{impl#0}` can stand in a path
            match sign {
                '{' if self.text[..at].ends_with("::") || at == 0 => depth += 1,
                '}' if depth > 0 => depth -= 1,
                _ if is_part(sign) && !self.text[at..].starts_with(": ") => {}
                _ => break,
            }
            end = at + sign.len_utf8();
        }
        let (word, rest) = self.text.split_at(end);
        self.text = rest;
        word
    }

    /// Whether a lifetime was here. rustc writes `'{erased}`, `'a/#0` and more.
    fn lifetime(&mut self) -> Option<bool> {
        if !self.eats("'") {
            return Some(false);
        }
        if self.eats("{") {
            self.inside()?;
        }
        // `'^0.Named(DefId(..))`
        while let Some(sign) = self.text.chars().next()
            && ![' ', ',', '>', ')', ']'].contains(&sign)
        {
            self.text = &self.text[sign.len_utf8()..];
            if sign == '(' {
                self.inside()?;
            }
        }
        Some(true)
    }

    /// Types up to this sign, which is taken. Lifetimes are left out.
    fn list(&mut self, end: &str) -> Option<Vec<Shape>> {
        let mut all = Vec::new();
        while !self.eats(end) {
            if !self.lifetime()? {
                all.push(self.shape()?);
            }
            let _ = self.eats(",") && self.eats(" ");
        }
        Some(all)
    }

    fn id(&mut self) -> Option<String> {
        self.eat("DefId(")?;
        path_of(self.inside()?)
    }

    fn mutable(&mut self) -> bool {
        self.eats("mut ")
    }

    fn shape(&mut self) -> Option<Shape> {
        let text = self.text;
        if self.eats("&") {
            if self.lifetime()? {
                self.eat(" ")?;
            }
            let is_mut = self.mutable();
            return Some(Shape::Reference(is_mut, self.shape()?.into()));
        }
        if self.eats("*") {
            let is_mut = self.mutable();
            let _ = self.eats("const ");
            return Some(Shape::Pointer(is_mut, self.shape()?.into()));
        }
        if self.eats("!") {
            return Some(Shape::Never);
        }
        if self.eats("[") {
            let of = self.shape()?;
            if self.eats("]") {
                return Some(Shape::Slice(of.into()));
            }
            self.eat("; ")?;
            let length = self.shape()?;
            self.eat("]")?;
            return Some(Shape::Array(of.into(), length.into()));
        }
        if self.eats("(") {
            // `(dyn A + B)` has no comma
            let mut inside = Reader {
                text: self.inside()?,
            };
            let is_tuple = inside.text.is_empty() || inside.text.ends_with(',');
            let mut all = Vec::new();
            while !inside.text.is_empty() {
                all.push(inside.shape()?);
                let _ = inside.eats(",") && inside.eats(" ");
            }
            return match all.len() == 1 && !is_tuple {
                true => all.pop(),
                false => Some(Shape::Tuple(all)),
            };
        }
        if self.eats("<") {
            let of = self.shape()?;
            self.eat(" as ")?;
            let of_trait = self.shape()?;
            self.eat(">::")?;
            // `<Lamp as Debug>::fmt::Shown`, a type in the code of a method
            let mut inner = Reader { text: self.text };
            if inner.word().contains("::") {
                let Shape::Named(name, args) = self.shape()? else {
                    return None;
                };
                return Some(Shape::Named(format!("<{of} as {of_trait}>::{name}"), args));
            }
            return Some(Shape::Assoc(
                of.into(),
                of_trait.into(),
                self.word().to_string(),
            ));
        }
        if self.eats("for<") {
            self.inside()?;
            self.eat(" ")?;
            return self.shape();
        }
        if self.eats("unsafe ") {
            return self.shape();
        }
        if self.eats("extern \"") {
            self.text = self.text.split_once("\" ")?.1;
            return self.shape();
        }
        if self.eats("fn(") {
            let mut inside = Reader {
                text: self.inside()?,
            };
            let mut params = Vec::new();
            while !inside.text.is_empty() && !inside.eats("...") {
                params.push(inside.shape()?);
                let _ = inside.eats(",") && inside.eats(" ");
            }
            let output = match self.eats(" -> ") {
                true => self.shape()?,
                false => Shape::Tuple(Vec::new()),
            };
            return Some(Shape::Function(params, output.into()));
        }
        if self.eats("Binder { value: ") {
            let value = self.shape()?;
            self.eat(", bound_vars: [")?;
            self.inside()?;
            self.eat(" }")?;
            return Some(value);
        }
        if self.eats("Alias(") {
            let mut inside = Reader {
                text: self.inside()?,
            };
            inside.text = inside.text.split_once("kind: ")?.1;
            let kind = inside.word();
            inside.eat(" { def_id: ")?;
            let path = inside.id()?;
            inside.eat(" }, args: [")?;
            if kind == "Opaque" {
                let path = path.split("::{opaque").next()?;
                return Some(Shape::Hidden(Hidden::Opaque, path.to_string()));
            }
            let mut args = inside.list("]")?.into_iter();
            let (of_trait, name) = path.rsplit_once("::")?;
            // `-> impl Shape` of a method of a trait is a type of the trait without a name
            if name.starts_with("{anon_assoc") {
                return Some(Shape::Hidden(Hidden::Opaque, of_trait.to_string()));
            }
            let of = args.next()?;
            let of_trait = Shape::Named(of_trait.to_string(), args.collect());
            return (kind == "Projection")
                .then(|| Shape::Assoc(of.into(), of_trait.into(), name.to_string()));
        }
        if self.eats("Coroutine(") {
            let mut inside = Reader {
                text: self.inside()?,
            };
            inside.id()?;
            inside.eat(", [")?;
            // `CoroutineArgsParts`: of the code around it, kind, what resumes it, what it yields, output, captures
            let mut args = inside.list("]")?;
            let captures = args.pop()?;
            return Some(Shape::Async(args.pop()?.into(), captures.into()));
        }
        if self.eats("async<") {
            let mut args = self.list(">")?;
            let captures = args.pop()?;
            return Some(Shape::Async(args.pop()?.into(), captures.into()));
        }
        if self.eats("Closure(") {
            let mut inside = Reader {
                text: self.inside()?,
            };
            inside.id()?;
            inside.eat(", [")?;
            // Before them are those of the code around it. The third last is its signature.
            let mut args = inside.list("]")?;
            let captures = args.pop()?;
            args.pop()?;
            return Some(Shape::Closure(args.pop()?.into(), captures.into()));
        }
        if self.eats("closure<") {
            let mut args = self.list(">")?;
            let captures = args.pop()?;
            return Some(Shape::Closure(args.pop()?.into(), captures.into()));
        }
        for (start, kind) in [
            ("CoroutineClosure(", Hidden::Closure),
            ("FnDef(", Hidden::Item),
        ] {
            if self.eats(start) {
                let path = Reader {
                    text: self.inside()?,
                }
                .id()?;
                return Some(Shape::Hidden(kind, path));
            }
        }
        // `impl Shape` of a parameter: `impl Fn(u8) -> u8/#0`
        if self.eats("impl ") {
            self.text = self.text.split_once("/#")?.1;
            self.word();
            return Some(Shape::Hidden(Hidden::Opaque, String::new()));
        }
        for (kind, word) in Hidden::ALL {
            if self.text.starts_with(&format!("{word}@")) {
                self.text = &self.text[word.len() + 1..];
                return Some(Shape::Hidden(kind, self.word().to_string()));
            }
        }
        if self.eats("dyn [") {
            let mut inside = Reader {
                text: self.inside()?,
            };
            let mut all = Vec::new();
            while !inside.text.is_empty() {
                let is_bound = inside.eats("Binder { value: ");
                if inside.eats("Trait(") {
                    all.push(inside.shape()?);
                    inside.eat(")")?;
                } else if inside.eats("AutoTrait(") {
                    all.push(Shape::Named(inside.id()?, Vec::new()));
                    inside.eat(")")?;
                } else if inside.eats("Projection(") {
                    inside.inside()?;
                } else {
                    all.push(inside.shape()?);
                }
                if is_bound {
                    inside.eat(", bound_vars: [")?;
                    inside.inside()?;
                    inside.eat(" }")?;
                }
                let _ = inside.eats(",") && inside.eats(" ");
            }
            if self.eats(" + '") {
                self.text = text.get(text.len() - self.text.len() - 1..)?;
                self.lifetime()?;
            }
            return Some(Shape::Object(all));
        }
        // As ploke writes it: `dyn a::B<u8> + Send`
        if self.eats("dyn ") {
            let mut all = vec![self.shape()?];
            while self.eats(" + ") {
                all.push(self.shape()?);
            }
            return Some(Shape::Object(all));
        }
        if self.eats("_")
            && !self
                .text
                .starts_with(|c: char| c.is_alphanumeric() || c == '_')
        {
            return Some(Shape::Hole);
        }
        self.text = text;
        let name = self.word();
        if name.is_empty() || name.starts_with(':') {
            return None;
        }
        // `T/#0`
        if self.eats("/#") {
            self.word();
        }
        // `3_usize`
        let is_number = name.starts_with(|c: char| c.is_ascii_digit());
        let name = if is_number {
            name.split('_').next()?
        } else {
            name
        };
        let args = match self.eats("<") {
            true => {
                let mut inside = Reader {
                    text: self.inside()?,
                };
                let mut all = Vec::new();
                while !inside.text.is_empty() {
                    // `Item = u8` of a trait
                    let assigns = inside
                        .text
                        .split([' ', ',', '<'])
                        .next()
                        .unwrap_or_default();
                    if inside.text[assigns.len()..].starts_with(" = ") {
                        inside.text = &inside.text[assigns.len() + 3..];
                        inside.shape()?;
                    } else if !inside.lifetime()? {
                        all.push(inside.shape()?);
                    }
                    let _ = inside.eats(",") && inside.eats(" ");
                }
                all
            }
            false => Vec::new(),
        };
        Some(Shape::Named(name.to_string(), args))
    }
}

/// Begins the path of a type in the code of a method: `<Lamp as Debug>::fmt::Shown` for rustc. Which impl it is, is not
/// compared.
pub(super) const IN_IMPL: &str = "{impl}";

/// Whether two paths can mean the same. rustc writes the shortest public one, `std::vec::Vec` for `alloc::vec::Vec` and
/// `std::str::Chars` for `core::str::iter::Chars`.
fn is_same_path(rustc: &str, ploke: &str) -> bool {
    if let Some(ploke) = ploke.strip_prefix(IN_IMPL) {
        return rustc.strip_suffix(ploke).is_some_and(|of| !of.is_empty());
    }
    // `const _: () = { .. }` is no part of a path for ploke
    let without = |path: &str| path.trim_start_matches("crate::").replace("::_::", "::");
    let (rustc, ploke) = (without(rustc), without(ploke));
    if rustc == ploke {
        return true;
    }
    let parts = |path: &str| path.split("::").map(str::to_string).collect_vec();
    let (rustc, ploke) = (parts(&rustc), parts(&ploke));
    let is_std =
        |path: &[String]| path.len() > 1 && ["std", "core", "alloc"].contains(&path[0].as_str());
    if !is_std(&rustc) || !is_std(&ploke) || rustc.last() != ploke.last() {
        return false;
    }
    let (short, long) = match rustc.len() <= ploke.len() {
        true => (&rustc[1..], &ploke[1..]),
        false => (&ploke[1..], &rustc[1..]),
    };
    let mut rest = long.iter();
    short.iter().all(|part| rest.any(|own| own == part))
}

/// What some names of `std` stand for. rustc has the type behind the name.
fn behind(path: &str, args: &[Shape]) -> Option<Shape> {
    let parts = path.split("::").collect_vec();
    let (package, name) = (*parts.first()?, *parts.last()?);
    if !["std", "core", "alloc"].contains(&package) {
        return None;
    }
    let named = |name: &str, args| Some(Shape::Named(format!("core::{name}"), args));
    let error = |of: &str| Shape::Named(format!("{package}::{of}::Error"), Vec::new());
    let result = |ok: Shape, err| named("result::Result", vec![ok, err]);
    match (&parts[1..], args) {
        (["fmt", "Result"], []) => return result(Shape::Tuple(Vec::new()), error("fmt")),
        (["io", .., "Result"], [ok]) => return result(ok.clone(), error("io")),
        (["sync", .., "AtomicPtr"], [of]) => {
            let of = Shape::Pointer(true, of.clone().into());
            return named("sync::atomic::Atomic", vec![of]);
        }
        _ => {}
    }
    let number = |name: &str| {
        let name = name.to_lowercase();
        let known = ["bool", "usize", "isize"].contains(&name.as_str())
            || name.trim_start_matches(['u', 'i']).parse::<u8>().is_ok();
        known.then(|| vec![Shape::Named(name, Vec::new())])
    };
    match (name.strip_prefix("Atomic"), name.strip_prefix("NonZero")) {
        (Some(of), _) => named("sync::atomic::Atomic", number(of)?),
        (_, Some(of)) => named("num::NonZero", number(of)?),
        _ => None,
    }
}

fn last(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

impl Shape {
    /// A type in the form of rustc's `Debug`, in the one of `Display` here, or as ploke writes it.
    pub fn read(text: &str) -> Option<Self> {
        let mut reader = Reader { text };
        let shape = reader.shape()?;
        reader.text.is_empty().then_some(shape)
    }

    /// The first type in the arguments that rustc writes behind an item.
    pub fn first_of(args: &str) -> Option<Self> {
        Reader { text: args }.shape()
    }

    /// Whether both are the same kind of type, or have the same name. Arguments are not compared.
    pub fn is_alike(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Named(a, _) | Self::Outside(a, _), Self::Named(b, _) | Self::Outside(b, _)) => {
                last(a) == last(b)
            }
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }

    pub fn has_hole(&self) -> bool {
        self.to_string()
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|word| word == "_")
    }

    /// `self` is the one of rustc.
    /// Gives each path that leads out of the package another name, if `called` has one. An item can have several paths.
    pub fn rename(&mut self, called: &dyn Fn(&str) -> Option<String>) {
        match self {
            Self::Named(name, parts) | Self::Outside(name, parts) => {
                if !name.starts_with("crate")
                    && name.contains("::")
                    && let Some(new) = called(name)
                {
                    *name = new;
                }
                parts.iter_mut().for_each(|part| part.rename(called));
            }
            Self::Reference(_, of) | Self::Pointer(_, of) | Self::Slice(of) => of.rename(called),
            Self::Array(of, other) | Self::Assoc(of, other, _) => {
                of.rename(called);
                other.rename(called);
            }
            Self::Tuple(parts) | Self::Object(parts) => {
                parts.iter_mut().for_each(|part| part.rename(called));
            }
            Self::Function(params, output) => {
                params.iter_mut().for_each(|part| part.rename(called));
                output.rename(called);
            }
            Self::Closure(_, captures) => captures.rename(called),
            Self::Async(output, captures) => {
                output.rename(called);
                captures.rename(called);
            }
            Self::Never | Self::Hidden(..) | Self::Hole => {}
        }
    }

    pub fn fit(&self, ploke: &Self) -> Fit {
        let one = |own: &Self, other: &Self| own.fit(other);
        let all = |own: &[Self], other: &[Self]| {
            // rustc also writes the arguments that are left out, such as the allocator
            let is_default =
                |ty: &Self| matches!(ty, Self::Named(name, _) if last(name) == "Global");
            let more = own.iter().skip(other.len());
            match own.len() < other.len() || !more.into_iter().all(is_default) {
                true => Fit::Wrong,
                false => {
                    let fits = own.iter().zip(other).map(|(own, other)| own.fit(other));
                    fits.max().unwrap_or(Fit::Same)
                }
            }
        };
        let when = |is_same: bool, fit: Fit| if is_same { fit } else { Fit::Wrong };
        if let Self::Named(name, args) | Self::Outside(name, args) = ploke
            && let Some(behind) = behind(name, args)
        {
            return self.fit(&behind).max(Fit::OtherName);
        }
        match (self, ploke) {
            (_, Self::Hole) => Fit::Partly,
            // Which impl gives it is not known, so it can be anything
            (_, Self::Assoc(of, of_trait, _)) if of.has_hole() || of_trait.has_hole() => {
                Fit::Partly
            }
            (Self::Named(name, own), Self::Named(other, args)) => {
                when(is_same_path(name, other), all(own, args))
            }
            (Self::Named(name, own), Self::Outside(other, args)) => {
                match last(name) == last(other) && own.len() >= args.len() {
                    true => own
                        .iter()
                        .zip(args)
                        .map(|(a, b)| a.fit(b))
                        .max()
                        .unwrap_or(Fit::Same),
                    false => Fit::OtherName,
                }
            }
            // An alias in another package can be anything
            (_, Self::Outside(..)) => Fit::OtherName,
            (Self::Reference(a, own), Self::Reference(b, other))
            | (Self::Pointer(a, own), Self::Pointer(b, other)) => when(a == b, one(own, other)),
            (Self::Slice(own), Self::Slice(other)) => one(own, other),
            (Self::Array(own, length), Self::Array(other, value)) => {
                one(own, other).max(one(length, value))
            }
            (Self::Tuple(own), Self::Tuple(other)) => {
                when(own.len() == other.len(), all(own, other))
            }
            (Self::Function(own, output), Self::Function(other, given)) => when(
                own.len() == other.len(),
                all(own, other).max(one(output, given)),
            ),
            (Self::Never, Self::Never) => Fit::Same,
            (Self::Object(own), Self::Object(other)) => {
                let fits = |of: &Self| {
                    let name = |ty: &Self| match ty {
                        Self::Named(name, _) | Self::Outside(name, _) => last(name).to_string(),
                        other => other.to_string(),
                    };
                    other.iter().any(|other| name(of) == name(other))
                };
                when(own.len() == other.len() && own.iter().all(fits), Fit::Same)
            }
            (Self::Assoc(own, of_trait, name), Self::Assoc(other, of_other, item)) => {
                let traits = match (&**of_trait, &**of_other) {
                    (Self::Named(a, own), Self::Named(b, other)) => {
                        when(last(a) == last(b), all(own, other))
                    }
                    _ => Fit::Wrong,
                };
                when(name == item, one(own, other).max(traits))
            }
            (Self::Hidden(own, _), Self::Hidden(other, _)) => when(own == other, Fit::Same),
            (Self::Closure(own, taken), Self::Closure(other, captures))
            | (Self::Async(own, taken), Self::Async(other, captures)) => {
                one(own, other).max(one(taken, captures))
            }
            _ => Fit::Wrong,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Shape {
        Shape::read(text).unwrap_or_else(|| panic!("not read: {text}"))
    }

    #[test]
    fn types_of_rustc_are_read() {
        for (rustc, wanted) in [
            (
                "&'{erased} mut std::vec::Vec<u8, std::alloc::Global>",
                "&mut std::vec::Vec<u8, std::alloc::Global>",
            ),
            (
                "std::slice::Iter<'{erased}, &'{erased} str>",
                "std::slice::Iter<&str>",
            ),
            ("m::G<T/#0, 3_usize>", "m::G<T, 3>"),
            (
                "[core::fmt::rt::Argument<'{erased}>; 1_usize]",
                "[core::fmt::rt::Argument; 1]",
            ),
            ("(&'{erased} usize,)", "(&usize,)"),
            (
                "Binder { value: fn(u8) -> u8, bound_vars: [] }",
                "fn(u8) -> u8",
            ),
            (
                "Alias(No, Alias { kind: Opaque { def_id: DefId(0:25 ~ b[abd5]::opaque::{opaque#0}) }, args: [], .. })",
                "impl@crate::opaque",
            ),
            (
                "Alias(No, Alias { kind: Projection { def_id: DefId(0:11 ~ b[abd5]::m::Tr::Out) }, args: [T/#0], .. })",
                "<T as crate::m::Tr>::Out",
            ),
            (
                "&'{erased} dyn [Binder { value: Trait(std::fmt::Debug), bound_vars: [] }, Binder { value: AutoTrait(DefId(2:43447 ~ core[699f]::marker::Send)), bound_vars: [] }] + '{erased}",
                "&dyn [std::fmt::Debug, core::marker::Send]",
            ),
            (
                "Closure(DefId(0:31 ~ b[abd5]::f::{closure#1}), [T/#0, i8, Binder { value: extern \"RustCall\" fn(()) -> i32, bound_vars: [] }, ()])",
                "closure<i8, ()>",
            ),
            (
                "Closure(DefId(0:31 ~ b[abd5]::f::{closure#1}), [i16, Binder { value: extern \"RustCall\" fn((&'^0 u8,)) -> i32, bound_vars: [Region(BrAnon)] }, (&'{erased} mut u8, std::string::String)])",
                "closure<i16, (&mut u8, std::string::String)>",
            ),
        ] {
            let shape = read(rustc);
            assert_eq!(shape.to_string(), wanted);
            assert_eq!(read(wanted), shape);
        }
    }

    #[test]
    fn types_are_compared() {
        for (rustc, ploke, wanted) in [
            (
                "std::vec::Vec<u8, std::alloc::Global>",
                "alloc::vec::Vec<u8>",
                Fit::Same,
            ),
            (
                "std::vec::Vec<u8, std::alloc::Global>",
                "alloc::vec::Vec<_>",
                Fit::Partly,
            ),
            (
                "std::vec::Vec<u8, std::alloc::Global>",
                "alloc::vec::Vec<u16>",
                Fit::Wrong,
            ),
            ("std::str::Chars", "core::str::iter::Chars", Fit::Same),
            ("std::fmt::Error", "std::io::error::Error", Fit::Wrong),
            ("a::Lamp", "crate::a::Lamp", Fit::Same),
            ("a::Lamp", "crate::b::Lamp", Fit::Wrong),
            ("a::go::Lamp", "crate::a::go::Lamp", Fit::Same),
            ("a::Cup::go::Lamp", "{impl}::go::Lamp", Fit::Same),
            ("a::Cup::go::Lamp", "{impl}::other::Lamp", Fit::Wrong),
            (
                "<a::Cup<S> as Debug>::go::Lamp<u8>",
                "{impl}::go::Lamp<u8>",
                Fit::Same,
            ),
            (
                "<a::Cup<S> as Debug>::go::Lamp<u8>",
                "{impl}::other::Lamp<u8>",
                Fit::Wrong,
            ),
            (
                "<a::Cup<S> as Debug>::go::Lamp<u8>",
                "{impl}::go::Lamp<i8>",
                Fit::Wrong,
            ),
            ("&str", "&mut str", Fit::Wrong),
            ("std::fmt::Error", "std::fmt::Result", Fit::Wrong),
            (
                "core::result::Result<(), core::fmt::Error>",
                "std::fmt::Result",
                Fit::OtherName,
            ),
            (
                "std::sync::atomic::Atomic<u16>",
                "std::sync::atomic::AtomicU16",
                Fit::OtherName,
            ),
            (
                "std::sync::atomic::Atomic<u16>",
                "std::sync::atomic::AtomicU32",
                Fit::Wrong,
            ),
            (
                "&std::num::NonZero<usize>",
                "&core::num::NonZeroUsize",
                Fit::OtherName,
            ),
            ("a::Lamp", "<_ as Shape>::Unit", Fit::Partly),
            ("a::Lamp", "<T as Shape>::Unit", Fit::Wrong),
            ("&str", "str", Fit::Wrong),
            ("closure<i8, (&u8,)>", "closure<_, _>", Fit::Partly),
            ("closure<i8, (&u8,)>", "closure<i8, (&u8,)>", Fit::Same),
            ("closure<i8, (&u8,)>", "closure<i16, (&u8,)>", Fit::Wrong),
            ("closure<i8, (&u8,)>", "closure<i8, (u8,)>", Fit::Wrong),
            (
                "std::collections::HashMap<u8, u8, S>",
                "std::collections::hash::map::HashMap<u8, u8>",
                Fit::Wrong,
            ),
        ] {
            assert_eq!(read(rustc).fit(&read(ploke)), wanted, "{rustc} and {ploke}");
        }
    }
}
