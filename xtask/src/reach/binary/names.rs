//! Names of functions, as `objdump` writes them and as pieces have them.

/// `<a::B<u8> as c::D>::e::<F>` is the path `a::B::e` of the trait `c::D`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Name {
    /// Without type arguments.
    pub path: String,
    pub of_trait: Option<String>,
}

/// `_` is what a pointer leads to in `<*const _>::add`.
const PRIMITIVES: [&str; 21] = [
    "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f16",
    "f32", "f64", "f128", "bool", "char", "str", "dyn", "_",
];

impl Name {
    pub fn read(text: &str) -> Self {
        let Some(end) = end_of_first(text) else {
            return Self {
                path: without_arguments(text),
                of_trait: None,
            };
        };
        let (inner, rest) = (&text[1..end], &text[end + 1..]);
        let (of, by) = match outside_brackets(inner, " as ") {
            Some(at) => (&inner[..at], Some(&inner[at + 4..])),
            None => (inner, None),
        };
        // `<<a::B>::c::D as E>::f`: the type is in a function.
        let of = without_pointers(of);
        let of = match of.starts_with('<') {
            true => Self::read(of).path,
            false => without_arguments(of),
        };
        Self {
            path: format!("{of}{}", without_arguments(rest)),
            of_trait: by.map(without_arguments),
        }
    }

    /// The first part of the path that names a package, or that of the trait. Empty for `[u8]` or `u8` alone.
    pub fn package(&self) -> &str {
        let first = |path: &str| path.find("::").unwrap_or(0);
        let is_name = |name: &str| {
            let is_letter = |letter: char| letter.is_alphanumeric() || letter == '_';
            !name.is_empty() && name.chars().all(is_letter) && !PRIMITIVES.contains(&name)
        };
        let own = &self.path[..first(&self.path)];
        match &self.of_trait {
            Some(by) if !is_name(own) || is_std(own) => {
                let by = &by[..first(by)];
                if is_std(by) && is_name(own) { own } else { by }
            }
            _ if is_name(own) => own,
            _ => "",
        }
    }

    /// The trait with the method: `c::D::e`.
    pub fn in_trait(&self) -> Option<String> {
        let name = last(&self.path);
        self.of_trait.as_ref().map(|by| format!("{by}::{name}"))
    }

    /// The same for a piece and its function. A piece has the trait as it is written, often without a path, and `{closure}` for
    /// each closure of a function.
    pub fn key(&self) -> String {
        let around = around(&self.path);
        let by = self.of_trait.as_deref().map(last).unwrap_or_default();
        let end = if around == self.path {
            ""
        } else {
            "::{closure}"
        };
        format!("{around} as {by}{end}")
    }

    /// For an impl in another module than the type: a piece has the module of the impl, and the compiler that of the type.
    pub fn loose_key(&self) -> Option<String> {
        let around = around(&self.path);
        let mut parts = around.rsplit("::");
        let (name, of) = (parts.next()?, parts.next()?);
        parts.next()?;
        let is_type = of.starts_with(|letter: char| letter.is_uppercase());
        let key = self.key();
        let end = key.strip_prefix(around)?;
        is_type.then(|| format!("{}::..::{of}::{name}{end}", self.package()))
    }
}

/// The numbers of a closure in its function, from the outside. `None` if one of them is not a number.
pub fn numbers(text: &str) -> Option<Vec<u32>> {
    let own = text[around(text).len()..].split("::").skip(1);
    let number = |part: &str| {
        part.strip_prefix("{closure#")?
            .strip_suffix('}')?
            .parse()
            .ok()
    };
    own.map(number).collect()
}

/// The function that a closure is written in: without each `::{closure#0}` at the end. For all else the same text.
pub fn around(text: &str) -> &str {
    let mut text = text;
    while let Some((before, last)) = text.rsplit_once("::")
        && last.starts_with("{closure")
        && last.ends_with('}')
    {
        text = before;
    }
    text
}

pub fn is_std(package: &str) -> bool {
    ["std", "core", "alloc", ""].contains(&package)
}

/// Whether the package comes with rustc: `std`, what the compiler makes itself, and the packages that `std` is built with. One of
/// crates.io can have the name of these last ones.
pub fn is_of_rust(package: &str) -> bool {
    const BELOW: [&str; 12] = [
        "__rustc",
        "addr2line",
        "adler2",
        "compiler_builtins",
        "gimli",
        "hashbrown",
        "memchr",
        "miniz_oxide",
        "object",
        "panic_unwind",
        "rustc_demangle",
        "std_detect",
    ];
    is_std(package) || BELOW.contains(&package)
}

pub fn last(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

/// The places and letters of a text with the depth of the brackets around each. The `>` of `->` is no bracket.
fn depths(text: &str) -> impl Iterator<Item = (usize, char, i32)> {
    let (mut depth, mut before) = (0, ' ');
    text.char_indices().map(move |(at, letter)| {
        match letter {
            '<' | '(' | '[' | '{' => depth += 1,
            '>' if before == '-' => {}
            '>' | ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
        before = letter;
        (at, letter, depth)
    })
}

/// The end of `<..>` at the start.
fn end_of_first(text: &str) -> Option<usize> {
    if !text.starts_with('<') {
        return None;
    }
    depths(text)
        .find(|(_, _, depth)| *depth == 0)
        .map(|(at, ..)| at)
}

fn outside_brackets(text: &str, wanted: &str) -> Option<usize> {
    let fits = |(at, letter, depth): &(usize, char, i32)| {
        *letter == ' ' && *depth == 0 && text[*at..].starts_with(wanted)
    };
    depths(text).find(fits).map(|(at, ..)| at)
}

fn without_pointers(mut of: &str) -> &str {
    let starts = ["&mut ", "&", "*const ", "*mut "];
    while let Some(rest) = starts.iter().find_map(|start| of.strip_prefix(start)) {
        of = rest;
    }
    of
}

fn without_arguments(text: &str) -> String {
    let (mut out, mut depth, mut before) = (String::new(), 0, ' ');
    for letter in text.chars() {
        match letter {
            '<' => depth += 1,
            '>' if before != '-' && depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(letter),
            _ => {}
        }
        before = letter;
    }
    let out = out.replace("::::", "::");
    out.trim_end_matches("::").to_string()
}
