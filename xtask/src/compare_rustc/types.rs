//! The type of each expression in code, as rustc has it, and what the compiler puts around the value: `--types`.
//!
//! `-Zunpretty=thir-tree` has each written expression as a `Scope` with its place. What the compiler adds stands right inside
//! of it and has no `Scope`: `Deref`, `Borrow`, a call of `Deref::deref`, and so on. So the innermost of these has the type of what is
//! written, and the others are the steps.
//!
//! What a macro makes is left out. `x?`, `x.await` and `0..3` are kept, though they become something else.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::io::BufRead;
use std::path::Path;

use itertools::Itertools;

use super::XtaskError;
use super::bodies::Place;
use super::failed;
use super::shape::Shape;

const SAVED: &str = "tests/rustc_types";

/// What rustc says about an expression or a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Typed {
    /// The type of what is written.
    pub ty: Shape,
    pub steps: Vec<Step>,
    /// The type after the steps.
    pub after: Option<Shape>,
    /// The function that an operator calls: `add`. Of one that the language has there is none.
    pub runs: Option<String>,
}

/// Something that the compiler does with a value and nobody wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Step {
    /// `*` of a reference or a `Box`.
    Deref,
    /// `*` that calls `Deref::deref`.
    CallsDeref,
    /// `*` that calls `DerefMut::deref_mut`.
    CallsDerefMut,
    Reference,
    Mutable,
    Raw,
    /// `!` as any type.
    Never,
    /// `&[u8; 3]` as `&[u8]`, `Box<Lamp>` as `Box<dyn Shape>`.
    Unsize,
    /// A function or closure as a `fn`.
    Function,
    /// `*mut` as `*const`, or `unsafe fn` for `fn`.
    Pointer,
}

impl Step {
    pub const ALL: [(Self, char, &str); 10] = [
        (Self::Deref, '*', "deref"),
        (Self::CallsDeref, 'D', "deref that is a call"),
        (Self::CallsDerefMut, 'E', "deref_mut that is a call"),
        (Self::Reference, '&', "reference"),
        (Self::Mutable, 'M', "mutable reference"),
        (Self::Raw, 'R', "raw pointer"),
        (Self::Never, '!', "never"),
        (Self::Unsize, 'U', "unsize"),
        (Self::Function, 'F', "function as a pointer"),
        (Self::Pointer, 'P', "other pointer"),
    ];

    fn sign(self) -> char {
        let mut all = Self::ALL.iter();
        all.find(|(step, ..)| *step == self)
            .expect("all are listed")
            .1
    }

    fn of_sign(sign: char) -> Option<Self> {
        let mut all = Self::ALL.iter();
        Some(all.find(|(_, own, _)| *own == sign)?.0)
    }
}

/// The types of a package by place.
#[derive(Debug, Default)]
pub struct Types {
    pub exprs: BTreeMap<Place, Typed>,
    /// The names that patterns make.
    pub names: BTreeMap<Place, Typed>,
    /// Places where rustc has several expressions with different types.
    pub several: BTreeSet<Place>,
    /// Types that [`Shape::read`] cannot read.
    pub unread: BTreeSet<String>,
}

/// An expression that has been read to its end.
#[derive(Debug)]
struct Done {
    ty: String,
    is_scope: bool,
    kind: String,
    /// The type of what is written, and what stands around it.
    written: String,
    steps: Vec<Step>,
    /// The function, if it is a call.
    calls: Option<String>,
    /// Whether the compiler makes the call out of an operator or adds it.
    is_made: bool,
    /// See [`Typed::runs`].
    runs: Option<String>,
    parts: Vec<Done>,
}

/// An expression or pattern whose lines are being read.
struct Open {
    indent: usize,
    is_pat: bool,
    ty: String,
    span: String,
    /// The line after `kind:`.
    kind: Option<String>,
    is_kind_next: bool,
    detail: String,
    is_made: bool,
    parts: Vec<Done>,
}

/// `src/a.rs:3:5: 3:9 (#0)`: the place, and whether it is written there as it is.
fn place_of(span: &str) -> Option<(Place, bool)> {
    let (span, context) = span.trim().trim_end_matches(',').rsplit_once(" (#")?;
    let (start, end) = span.rsplit_once(": ")?;
    let (rest, column) = start.rsplit_once(':')?;
    let (file, line) = rest.rsplit_once(':')?;
    let place = (file.to_string(), format!("{line}:{column}-{end}"));
    (!file.starts_with('/') && !file.starts_with('<')).then_some((place, context == "0)"))
}

impl Open {
    fn step(&self) -> Option<Step> {
        let kind = self.kind.as_deref()?;
        let word = kind.split([' ', '(', '{']).next()?;
        Some(match word {
            "Deref" => Step::Deref,
            "Borrow" if self.detail.contains("Mut") => Step::Mutable,
            "Borrow" => Step::Reference,
            "RawBorrow" => Step::Raw,
            "NeverToAny" => Step::Never,
            "Pointer" if self.detail.contains("Unsize") => Step::Unsize,
            "Pointer" if self.detail.contains("Fn") => Step::Function,
            "Pointer" => Step::Pointer,
            _ => return None,
        })
    }

    fn done(mut self) -> Done {
        let kind = self.kind.clone().unwrap_or_default();
        let is_scope = kind.starts_with("Scope");
        let is_call = kind.starts_with("Call");
        let calls = is_call.then(|| self.parts.first().map(|fun| fun.ty.clone()));
        let calls = calls.flatten();
        let runs = calls.as_deref().filter(|_| self.is_made);
        let mut done = Done {
            runs: runs.and_then(name_of),
            written: self.ty.clone(),
            ty: std::mem::take(&mut self.ty),
            is_scope,
            calls,
            is_made: self.is_made,
            steps: Vec::new(),
            parts: Vec::new(),
            kind,
        };
        let step = self.step();
        if is_scope {
            if let Some(inner) = self.parts.pop() {
                done.written = inner.written;
                done.steps = inner.steps;
                done.kind = inner.kind;
                done.calls = inner.calls;
                done.runs = inner.runs;
                done.is_made = inner.is_made;
                done.parts = inner.parts;
            }
            return done;
        }
        // Only what the compiler adds is right around something without a `Scope`. A static is an address behind a `Deref`.
        if let (Some(step), [inner]) = (step, &mut self.parts[..])
            && !inner.is_scope
            && !["StaticRef", "ThreadLocalRef"]
                .iter()
                .any(|kind| inner.kind.starts_with(kind))
        {
            let calls_deref = inner.is_made
                && inner.calls.as_deref().is_some_and(|name| {
                    name.contains("::Deref::deref)") || name.contains("::DerefMut::deref_mut)")
                });
            let is_operator = inner.is_made && inner.steps.is_empty();
            let deref = match inner.calls.as_deref() {
                Some(name) if name.contains("::DerefMut::deref_mut)") => Step::CallsDerefMut,
                _ => Step::CallsDeref,
            };
            match (step, &mut inner.parts[..]) {
                (Step::Deref, [_, of]) if calls_deref && !of.is_scope => {
                    done.written = std::mem::take(&mut of.written);
                    done.steps = std::mem::take(&mut of.steps);
                    // The reference that `deref` takes
                    done.steps.pop();
                    done.steps.push(deref);
                    done.runs = of.runs.take();
                }
                // A written `*x` or `x[i]` that calls a function
                (Step::Deref, _) if is_operator => done.runs = inner.runs.take(),
                _ => {
                    done.runs = inner.runs.take();
                    done.written = std::mem::take(&mut inner.written);
                    done.steps = std::mem::take(&mut inner.steps);
                    done.steps.push(step);
                }
            }
        }
        done.parts = self.parts;
        // Only the parts right below are asked for
        done.parts.iter_mut().for_each(|part| part.parts.clear());
        done
    }
}

/// `add` of `FnDef(DefId(2:1 ~ core[6]::ops::arith::Add::add), [..])`.
fn name_of(function: &str) -> Option<String> {
    let (_, path) = function.split_once("DefId(")?;
    let (path, _) = path.split_once(')')?;
    let (_, name) = path.rsplit_once("::")?;
    Some(name.to_string())
}

pub fn read(printed: impl BufRead) -> Result<Types, XtaskError> {
    let mut types = Types::default();
    let mut shapes: HashMap<String, Option<Shape>> = HashMap::new();
    let mut open: Vec<Open> = Vec::new();
    for line in printed.lines() {
        let line = line.map_err(|e| failed("rustc", e))?;
        let text = line.trim_start();
        let indent = line.len() - text.len();
        if text == "Expr {" || text == "Pat {" {
            open.push(Open {
                indent,
                is_pat: text == "Pat {",
                ty: String::new(),
                span: String::new(),
                kind: None,
                is_kind_next: false,
                detail: String::new(),
                is_made: false,
                parts: Vec::new(),
            });
            continue;
        }
        if text.contains("kind: Binding { name: ") {
            types.add_names_in(text, &mut shapes);
        }
        let Some(own) = open.last_mut() else {
            continue;
        };
        if own.is_kind_next && !text.is_empty() {
            own.kind = Some(text.to_string());
            own.is_kind_next = false;
        } else if indent == own.indent + 4 {
            if let Some(ty) = text.strip_prefix("ty: ") {
                own.ty = ty.to_string();
            } else if let Some(span) = text.strip_prefix("span: ") {
                own.span = span.to_string();
            } else if text.trim_end() == "kind:" {
                own.is_kind_next = true;
            }
        } else if own.is_pat {
            if text == "Binding {" && indent == own.indent + 8 {
                own.kind = Some(text.to_string());
            } else if indent == own.indent + 12
                && own.kind.is_some()
                && let Some(ty) = text.strip_prefix("ty: ")
            {
                own.detail = ty.to_string();
            }
        } else if text == "from_hir_call: false" {
            own.is_made = true;
        } else if text.starts_with("borrow_kind: ") || text.starts_with("cast: ") {
            own.detail = text.to_string();
        }
        if text != "}" || indent != own.indent {
            continue;
        }
        let own = open.pop().expect("it was there");
        let span = place_of(&own.span);
        if own.is_pat {
            if let (Some(_), Some((place, true))) = (&own.kind, span) {
                types.add_name(place, &own.detail, &mut shapes);
            }
            continue;
        }
        let done = own.done();
        if done.is_scope
            && let Some((place, is_plain)) = span
            && (is_plain || is_made(&done))
        {
            types.add(place, &done, &mut shapes);
        }
        if let Some(around) = open.last_mut() {
            around.parts.push(done);
        }
    }
    // `x?` makes names, which have the place of all of it
    let is_made = |place: &Place| types.exprs.contains_key(place);
    let made = types.names.keys().filter(|place| is_made(place));
    for place in made.cloned().collect_vec() {
        types.names.remove(&place);
    }
    Ok(types)
}

/// `x?`, `x.await` and `0..3`.
fn is_made(done: &Done) -> bool {
    if done.kind.starts_with("Adt") {
        let name = done.written.split('<').next().unwrap_or_default();
        return name.contains("::ops::Range");
    }
    let of = done.parts.first().and_then(|of| of.calls.as_deref());
    done.kind.starts_with("Match")
        && of.is_some_and(|name| {
            name.contains("::Try::branch)") || name.contains("::IntoFuture::into_future)")
        })
}

impl Types {
    fn shape(&mut self, text: &str, shapes: &mut HashMap<String, Option<Shape>>) -> Option<Shape> {
        if let Some(known) = shapes.get(text) {
            return known.clone();
        }
        let shape = Shape::read(text);
        if shape.is_none() {
            self.unread.insert(text.to_string());
        }
        shapes.insert(text.to_string(), shape.clone());
        shape
    }

    fn add(&mut self, place: Place, done: &Done, shapes: &mut HashMap<String, Option<Shape>>) {
        let Some(ty) = self.shape(&done.written, shapes) else {
            return;
        };
        let after = match done.steps.is_empty() {
            true => None,
            false => match self.shape(&done.ty, shapes) {
                Some(after) => Some(after),
                None => return,
            },
        };
        let typed = Typed {
            ty,
            steps: done.steps.clone(),
            after,
            runs: done.runs.clone(),
        };
        if self.exprs.get(&place).is_some_and(|own| *own != typed) {
            self.several.insert(place);
            return;
        }
        self.exprs.insert(place, typed);
    }

    fn add_name(&mut self, place: Place, ty: &str, shapes: &mut HashMap<String, Option<Shape>>) {
        if let Some(ty) = self.shape(ty, shapes) {
            let typed = Typed {
                ty,
                steps: Vec::new(),
                after: None,
                runs: None,
            };
            self.names.insert(place, typed);
        }
    }

    /// The pattern of an `if let` is on one line:
    /// `Pat { ty: &u8, span: a.rs:3:5: 3:6 (#0), extra: None, kind: Binding { name: "t", .., ty: &u8, subpattern: ..`.
    fn add_names_in(&mut self, line: &str, shapes: &mut HashMap<String, Option<Shape>>) {
        for (at, _) in line.match_indices("kind: Binding { name: ") {
            let span = line[..at].rfind("span: ").map(|start| &line[start + 6..at]);
            let place = span.and_then(|span| place_of(&span[..=span.find(')')?]));
            let ty = line[at..]
                .find("}), ty: ")
                .or_else(|| line[at..].find(")), ty: "));
            let ty = ty.map(|start| &line[at + start + 8..]);
            let ty = ty.and_then(|ty| Some(&ty[..ty.find(", subpattern: ")?]));
            if let (Some((place, true)), Some(ty)) = (place, ty) {
                self.add_name(place, ty, shapes);
            }
        }
    }
}

/// The parts of a place, to sort by: `12:5-12:9`.
fn numbers(place: &str) -> Vec<usize> {
    let parts = place.split([':', '-']);
    parts.filter_map(|part| part.parse().ok()).collect()
}

pub fn save(package: &str, types: &Types) -> Result<(), XtaskError> {
    let exprs = types.exprs.iter().map(|(place, typed)| (place, "", typed));
    let exprs = exprs.filter(|(place, ..)| !types.several.contains(*place));
    let names = types.names.iter().map(|(place, typed)| (place, "=", typed));
    let mut all = exprs.chain(names).collect_vec();
    all.sort_by_cached_key(|(place, sign, _)| (place.0.clone(), numbers(&place.1), *sign));
    let used = all
        .iter()
        .flat_map(|(.., typed)| [Some(&typed.ty), typed.after.as_ref()]);
    let counts = used.flatten().map(Shape::to_string).counts();
    // The most frequent types get the shortest numbers
    let counts = counts
        .into_iter()
        .sorted_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let names = counts.map(|(name, _)| name).collect_vec();
    let numbers_of: HashMap<_, _> = names.iter().zip(0..).collect();
    let mut text = String::from(
        "# The types of a package, then under each file the places of expressions and the number of the type. `=` is a name\n\
         # in a pattern. After it stands what the compiler does with the value, and the type that this gives. After a `+`\n\
         # stands what an operator calls. See `xtask/src/compare_rustc/types.rs`\n",
    );
    for name in &names {
        writeln!(text, "{name}").expect("write to a string");
    }
    let number = |ty: &Shape| numbers_of[&ty.to_string()];
    let (mut file, mut line) = ("", 0);
    for (place, sign, typed) in all {
        if place.0 != file {
            (file, line) = (&place.0, 0);
            write!(text, "\n@{file}").expect("write to a string");
        }
        let [first, from, last, to] = numbers(&place.1)[..] else {
            return Err(failed(package, format!("no place: {place:?}")));
        };
        if first != line {
            line = first;
            write!(text, "\n{line}:").expect("write to a string");
        }
        let end = match last == first {
            true => to.to_string(),
            false => format!("{last}:{to}"),
        };
        write!(text, " {sign}{from}-{end}/{}", number(&typed.ty)).expect("write to a string");
        if let Some(after) = &typed.after {
            let steps: String = typed.steps.iter().map(|step| step.sign()).collect();
            write!(text, "{steps}{}", number(after)).expect("write to a string");
        }
        if let Some(name) = &typed.runs {
            write!(text, "+{name}").expect("write to a string");
        }
    }
    text.push('\n');
    std::fs::create_dir_all(SAVED).map_err(|e| failed(SAVED, e))?;
    let path = Path::new(SAVED).join(format!("{package}.txt"));
    std::fs::write(&path, text).map_err(|e| failed(path.display(), e))?;
    println!(
        "{}: {} expressions, {} names, {} types, several at one place {}, not read {}",
        path.display(),
        types.exprs.len(),
        types.names.len(),
        names.len(),
        types.several.len(),
        types.unread.len(),
    );
    types
        .unread
        .iter()
        .take(20)
        .for_each(|text| println!("  not read: {text}"));
    Ok(())
}

pub fn saved(package: &str) -> Result<Types, XtaskError> {
    let path = Path::new(SAVED).join(format!("{package}.txt"));
    let text = std::fs::read_to_string(&path).map_err(|e| failed(path.display(), e))?;
    let (names, places) = text.split_once("\n\n").unwrap_or((&text, ""));
    let names = names.lines().filter(|line| !line.starts_with("# "));
    let wrong = |what: &str| failed(path.display(), format!("cannot read `{what}`"));
    let names = names.map(|name| Shape::read(name).ok_or_else(|| wrong(name)));
    let names: Vec<Shape> = names.collect::<Result<_, _>>()?;
    let mut types = Types::default();
    let mut file = "";
    for line in places.lines().filter(|line| !line.is_empty()) {
        if let Some(name) = line.strip_prefix('@') {
            file = name;
            continue;
        }
        let (number, all) = line.split_once(": ").ok_or_else(|| wrong(line))?;
        for one in all.split(' ') {
            let read = || {
                let is_name = one.starts_with('=');
                let (columns, said) = one.trim_start_matches('=').split_once('/')?;
                let (said, runs) = match said.split_once('+') {
                    Some((said, runs)) => (said, Some(runs.to_string())),
                    None => (said, None),
                };
                let (from, to) = columns.split_once('-')?;
                let end = match to.contains(':') {
                    true => to.to_string(),
                    false => format!("{number}:{to}"),
                };
                let place = (file.to_string(), format!("{number}:{from}-{end}"));
                let digits = |text: &str| text.find(|c: char| !c.is_ascii_digit());
                let first = digits(said).unwrap_or(said.len());
                let ty = names.get(said[..first].parse::<usize>().ok()?)?.clone();
                let rest = &said[first..];
                let last = rest
                    .find(|c: char| c.is_ascii_digit())
                    .unwrap_or(rest.len());
                let steps: Option<Vec<_>> = rest[..last].chars().map(Step::of_sign).collect();
                let after = match rest[last..].is_empty() {
                    true => None,
                    false => Some(names.get(rest[last..].parse::<usize>().ok()?)?.clone()),
                };
                let typed = Typed {
                    ty,
                    steps: steps?,
                    after,
                    runs,
                };
                Some((is_name, place, typed))
            };
            let (is_name, place, typed) = read().ok_or_else(|| wrong(one))?;
            let to = if is_name {
                &mut types.names
            } else {
                &mut types.exprs
            };
            to.insert(place, typed);
        }
    }
    Ok(types)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A written expression at these columns of line 3, around what is in it.
    fn scope(columns: (usize, usize), ty: &str, inner: &str) -> String {
        let inner = format!("Scope {{\n    value:\n{}\n}}", shifted(inner, 8));
        expr(columns, ty, &inner)
    }

    fn expr((from, to): (usize, usize), ty: &str, kind: &str) -> String {
        let span = format!("src/lib.rs:3:{from}: 3:{to} (#0)");
        let kind = shifted(kind, 8);
        format!("Expr {{\n    ty: {ty}\n    span: {span}\n    kind: \n{kind}\n}}")
    }

    fn shifted(text: &str, by: usize) -> String {
        let lines = text.lines().map(|line| format!("{:by$}{line}", ""));
        lines.collect_vec().join("\n")
    }

    fn call(name: &str, is_written: bool, args: &str, ty: &str, columns: (usize, usize)) -> String {
        let id = format!("FnDef(DefId(2:1 ~ core[6]::ops::{name}), [])");
        let fun = expr(columns, &id, "ZstLiteral(user_ty: None)");
        let fun = format!(
            "Call {{\n    from_hir_call: {is_written}\n    fun:\n{}\n    args: [\n{}\n    ]\n}}",
            shifted(&fun, 8),
            shifted(args, 8)
        );
        expr(columns, ty, &fun)
    }

    fn only(text: &str) -> Vec<(String, String)> {
        let types = read(text.as_bytes()).unwrap();
        assert_eq!(types.unread, BTreeSet::new());
        let all = types.exprs.into_iter().map(|((_, place), typed)| {
            let steps: String = typed.steps.iter().map(|step| step.sign()).collect();
            let after = typed.after.map(|ty| format!(" {steps} {ty}"));
            let runs = typed.runs.map(|name| format!(" + {name}"));
            let [after, runs] = [after, runs].map(Option::unwrap_or_default);
            (place, format!("{}{after}{runs}", typed.ty))
        });
        all.collect()
    }

    fn said(place: &str, text: &str) -> (String, String) {
        (place.to_string(), text.to_string())
    }

    #[test]
    fn what_the_compiler_adds_is_told_from_what_is_written() {
        let name = expr((5, 6), "std::string::String", "VarRef {\n}");
        let borrowed = |inner: &str, ty: &str| {
            let kind = format!("Borrow (\n    Shared\n{}\n)", shifted(inner, 4));
            expr((5, 6), ty, &kind)
        };
        let deref = |inner: &str| {
            let kind = format!("Deref {{\n{}\n}}", shifted(inner, 4));
            expr((5, 6), "str", &kind)
        };
        // `x` as `&str`: `&*Deref::deref(&x)`
        let taken = borrowed(&name, "&'{erased} std::string::String");
        let made = call(
            "deref::Deref::deref",
            false,
            &taken,
            "&'{erased} str",
            (5, 6),
        );
        let all = scope(
            (5, 6),
            "&'{erased} str",
            &borrowed(&deref(&made), "&'{erased} str"),
        );
        assert_eq!(only(&all), [said("3:5-3:6", "std::string::String D& &str")]);

        // `*x`, which is written, calls the same function
        // The borrow belongs to `x`
        let taken = scope((6, 7), "&'{erased} std::string::String", &taken);
        let made = call(
            "deref::Deref::deref",
            false,
            &taken,
            "&'{erased} str",
            (5, 7),
        );
        let all = scope((5, 7), "str", &deref(&made));
        let inner = said("3:6-3:7", "std::string::String & &std::string::String");
        let wanted = [said("3:5-3:7", "str + deref"), inner.clone()];
        assert_eq!(only(&all), wanted);

        // `x.deref()`, whose value is borrowed again
        let made = call(
            "deref::Deref::deref",
            true,
            &taken,
            "&'{erased} str",
            (5, 14),
        );
        let all = scope(
            (5, 14),
            "&'{erased} str",
            &borrowed(&deref(&made), "&'{erased} str"),
        );
        let wanted = [said("3:5-3:14", "&str *& &str"), inner];
        assert_eq!(only(&all), wanted);
    }

    #[test]
    fn what_macros_make_is_left_out() {
        let all = scope((5, 6), "u8", &expr((5, 6), "u8", "Literal( lit: 3)"));
        assert_eq!(only(&all).len(), 1);
        assert_eq!(only(&all.replace("(#0)", "(#4)")), []);
    }
}
