//! `--limits`: how many functions each kind of work could settle at most. It takes the types that rustc knows in place of those
//! that ploke does not know yet, so it says what the types of expressions are worth, and what is left after them.
//!
//! An estimate, and never an answer: types are told apart by their last name, and a type parameter by having no path.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use ploke_core::Answer;
use syn::visit::{self, Visit};

use super::facts::{By, Facts, Gap, Group, PieceId, PieceKind, Reason, Step, Target};
use super::lists::{Forbidden, Guard};
use super::mir::{self, Body, first, is_builtin, is_named, last, path_before, type_and_trait};
use super::spread::{Verdict, parts, spread};
use crate::XtaskError;
use crate::compare_rustc::failed;

/// Types of `std` that hold code or a value of which their type says nothing.
const HIDING: [&str; 12] = [
    "std::io::Error",
    "std::task::Waker",
    "std::task::Context",
    "std::process::Command",
    "std::process::Child",
    "std::thread::JoinHandle",
    "std::thread::ScopedJoinHandle",
    "std::thread::Thread",
    "std::thread::Builder",
    "std::backtrace::Backtrace",
    "std::fmt::Arguments",
    "std::panic::PanicHookInfo",
];

/// The structs, enums and unions of the workspace by their name, each with its package and the types of its fields.
#[derive(Default)]
struct Types {
    own: HashMap<String, Vec<(String, Vec<syn::Type>)>>,
    /// Names that a path with `std::` has in what rustc says, and those of other packages.
    std: HashSet<String>,
    foreign: HashSet<String>,
}

struct Fields<'t>(&'t mut Types, String);

impl<'ast> Visit<'ast> for Fields<'_> {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        let (name, fields): (_, Vec<&syn::Fields>) = match item {
            syn::Item::Struct(item) => (&item.ident, vec![&item.fields]),
            syn::Item::Enum(item) => (
                &item.ident,
                item.variants.iter().map(|one| &one.fields).collect(),
            ),
            syn::Item::Union(item) => (&item.ident, Vec::new()),
            _ => return visit::visit_item(self, item),
        };
        let fields = fields.into_iter().flatten().map(|field| field.ty.clone());
        let all = self.0.own.entry(name.to_string()).or_default();
        all.push((self.1.clone(), fields.collect()));
    }
}

fn rust_files(folder: &Path, files: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        match path.is_dir() {
            true => rust_files(&path, files)?,
            false if path.extension().is_some_and(|end| end == "rs") => files.push(path),
            false => {}
        }
    }
    Ok(())
}

/// What is dropped with a value, as reasons that are left, and types of ours that it holds.
#[derive(Default)]
struct Held {
    reasons: u32,
    own: HashSet<String>,
}

struct Walk<'t> {
    types: &'t Types,
    ours: &'t HashSet<&'t str>,
    package: String,
    /// Within a field a name without a path can be anything, and a parameter was given with the type outside.
    is_field: bool,
    held: Held,
}

impl Walk<'_> {
    fn args(&mut self, path: &syn::Path) {
        for part in &path.segments {
            if let syn::PathArguments::AngleBracketed(args) = &part.arguments {
                for arg in &args.args {
                    if let syn::GenericArgument::Type(ty) = arg {
                        self.ty(ty);
                    }
                }
            }
        }
    }

    fn ty(&mut self, ty: &syn::Type) {
        match ty {
            syn::Type::Array(of) => self.ty(&of.elem),
            syn::Type::Slice(of) => self.ty(&of.elem),
            syn::Type::Paren(of) => self.ty(&of.elem),
            syn::Type::Group(of) => self.ty(&of.elem),
            syn::Type::Tuple(of) => of.elems.iter().for_each(|ty| self.ty(ty)),
            syn::Type::TraitObject(_) => self.held.reasons |= Reason::HeldValue.bit(),
            // Known as soon as the body that gives it is.
            syn::Type::ImplTrait(_) => self.held.reasons |= Reason::Drop.bit(),
            syn::Type::Path(of) if of.qself.is_some() && self.is_field => {}
            syn::Type::Path(of) if of.qself.is_some() => {
                self.held.reasons |= Reason::Parameter.bit();
            }
            syn::Type::Path(of) => self.path(&of.path),
            _ => {}
        }
    }

    fn path(&mut self, path: &syn::Path) {
        let names: Vec<_> = path
            .segments
            .iter()
            .map(|part| part.ident.to_string())
            .collect();
        let name = names.last().expect("a path has a name");
        let is_std = ["std", "core", "alloc"].contains(&&names[0][..]);
        let is_known = |set: &HashSet<String>| names.len() == 1 && set.contains(name);
        if names.len() == 1 && super::source::NUMBERS.contains(&&name[..])
            || ["bool", "char", "str", "PhantomData", "ManuallyDrop"].contains(&&name[..])
        {
            return;
        }
        self.held.reasons |= match () {
            () if name == "Closure_" => Reason::Drop.bit(),
            () if is_std => match HIDING.contains(&&names.join("::")[..]) {
                true => Reason::HeldValue.bit(),
                false => Reason::Drop.bit(),
            },
            () if self.types.own.contains_key(name)
                && (names.len() == 1 || self.ours.contains(&names[0][..]) || self.is_field) =>
            {
                if self.held.own.insert(name.clone()) {
                    let around = (self.package.clone(), self.is_field);
                    let all = &self.types.own[name];
                    let start = match &names[..] {
                        [start, _, ..] if start != "crate" => start.clone(),
                        _ => self.package.clone(),
                    };
                    let is_there = |package: &String| all.iter().any(|(own, _)| own == package);
                    let home = [start, self.package.clone()].into_iter().find(is_there);
                    self.is_field = true;
                    for (package, fields) in all {
                        if home.as_ref().is_none_or(|home| home == package) {
                            self.package.clone_from(package);
                            fields.iter().for_each(|ty| self.ty(ty));
                        }
                    }
                    (self.package, self.is_field) = around;
                }
                Reason::Drop.bit()
            }
            () if self.is_field && is_known(&self.types.std) => {
                match HIDING
                    .iter()
                    .any(|one| *one != "std::io::Error" && last(one) == name)
                {
                    true => Reason::HeldValue.bit(),
                    false => Reason::Drop.bit(),
                }
            }
            () if self.is_field && names.len() == 1 => match is_known(&self.types.foreign) {
                true => Reason::PackageDrop.bit(),
                false => 0,
            },
            () if names.len() == 1 => Reason::Parameter.bit(),
            () => Reason::PackageDrop.bit(),
        };
        self.args(path);
    }
}

/// A type as rustc writes it, without what `syn` cannot read: `{closure@src/lib.rs:3:1: 3:5}`, `'?3`.
fn parse(text: &str) -> Option<syn::Type> {
    let mut out = String::new();
    let mut depth = 0;
    for letter in text.chars() {
        match letter {
            '{' => {
                if depth == 0 {
                    out.push_str("Closure_");
                }
                depth += 1;
            }
            '}' => depth -= 1,
            _ if depth > 0 => {}
            _ => out.push(letter),
        }
    }
    syn::parse_str(&out.replace("'?", "'r")).ok()
}

impl Types {
    fn read(bodies: &[(String, Vec<Body>)]) -> Result<Self, XtaskError> {
        let mut types = Self::default();
        let mut files = Vec::new();
        rust_files(Path::new("crates"), &mut files).map_err(|e| failed("crates", e))?;
        for file in files
            .iter()
            .filter(|file| file.components().any(|part| part.as_os_str() == "src"))
        {
            let text = std::fs::read_to_string(file).map_err(|e| failed(file.display(), e))?;
            if let Ok(code) = syn::parse_file(&text) {
                let package = file
                    .components()
                    .rev()
                    .skip_while(|part| part.as_os_str() != "src");
                let package = package
                    .skip(1)
                    .next()
                    .map(|part| part.as_os_str().to_string_lossy());
                let package = package.unwrap_or_default().replace('-', "_");
                Fields(&mut types, package).visit_file(&code);
            }
        }
        for text in bodies
            .iter()
            .flat_map(|(_, all)| all)
            .flat_map(|body| &body.calls)
        {
            for path in text.split(|c: char| !c.is_alphanumeric() && c != ':' && c != '_') {
                let name = last(path);
                if path.contains("::") && name.starts_with(char::is_uppercase) {
                    let is_std = ["std", "core", "alloc"].contains(&first(path));
                    let set = if is_std {
                        &mut types.std
                    } else {
                        &mut types.foreign
                    };
                    set.insert(name.to_string());
                }
            }
        }
        Ok(types)
    }

    fn held(&self, text: &str, package: &str, ours: &HashSet<&str>) -> Held {
        let mut walk = Walk {
            types: self,
            ours,
            package: package.to_string(),
            is_field: false,
            held: Held::default(),
        };
        match parse(text) {
            Some(ty) => walk.ty(&ty),
            None => walk.held.reasons |= Reason::Unread.bit(),
        }
        walk.held
    }
}

/// What one call or drop of rustc is for the graph.
struct Found {
    steps: Vec<Target>,
    reasons: u32,
}

fn found(
    call: &str,
    facts: &Facts,
    by_name: &HashMap<&str, Vec<usize>>,
    types: &Types,
    (package, ours): (&str, &HashSet<&str>),
) -> Found {
    let mut steps = Vec::new();
    let short = |path: &str| last(path.trim_end_matches('>')).to_string();
    let named = |name: &str| by_name.get(name).map(Vec::as_slice).unwrap_or_default();
    if let Some(dropped) = call.strip_prefix("drop of ") {
        let held = types.held(dropped, package, ours);
        for piece in named("drop") {
            let (of, by) = type_and_trait(&facts.pieces[*piece].path);
            if by.is_some_and(|by| last(by) == "Drop") && held.own.contains(&short(of)) {
                steps.push(Target::Piece(PieceId(*piece as u32)));
            }
        }
        return Found {
            steps,
            reasons: held.reasons,
        };
    }
    let mut reasons = 0;
    let (of, by) = type_and_trait(call);
    if ["move ", "copy ", "const "]
        .iter()
        .any(|start| call.starts_with(start))
    {
        reasons |= Reason::FunctionValue.bit();
    } else if is_builtin(call) {
        // Nothing runs.
    } else if let Some(by) = by {
        let of = of.trim_start_matches(['&', ' ']).trim_start_matches("mut ");
        let is_own_trait = ours.contains(first(by));
        let is_std_trait = ["std", "core", "alloc"].contains(&first(by));
        if of.starts_with("impl ") {
            reasons |= Reason::Parameter.bit();
        } else if of.starts_with("dyn ") || of.starts_with("std::boxed::Box<dyn ") {
            reasons |= Reason::Dyn.bit();
        } else if of.starts_with('{') {
            // The closure is a piece of its own, and counts for whoever writes it.
        } else if !of.contains("::")
            && of.starts_with(char::is_uppercase)
            && !types.own.contains_key(of)
        {
            reasons |= Reason::Parameter.bit();
        } else {
            let own = named(last(call)).iter().filter(|piece| {
                let (own, own_by) = type_and_trait(&facts.pieces[**piece].path);
                let is_impl = short(own) == short(of.split('<').next().unwrap_or(of))
                    && own_by.is_some_and(|own_by| short(own_by) == short(by));
                let is_default = own_by.is_none() && is_own_trait && short(own) == short(by);
                is_impl || is_default
            });
            steps.extend(own.map(|piece| Target::Piece(PieceId(*piece as u32))));
            if steps.is_empty() {
                reasons |= match () {
                    () if is_std_trait => Reason::StdNotRead.bit(),
                    () if is_own_trait => Reason::NotInGraph.bit(),
                    () => Reason::PackageNotRead.bit(),
                };
            }
        }
    } else {
        let start = first(call);
        let is_ours = ours.contains(start) || path_before(call).is_none();
        if is_ours {
            let own = named(last(call)).iter();
            let own = own.filter(|piece| is_named(&facts.pieces[**piece].path, call, ours));
            steps.extend(own.map(|piece| Target::Piece(PieceId(*piece as u32))));
            // `a::<impl b::Lamp>::go` came here as `a::go`.
            if steps.is_empty()
                && let Some(module) = path_before(call)
            {
                let module = format!("::{}::", last(module));
                let own = named(last(call)).iter();
                let own = own.filter(|piece| facts.pieces[**piece].path.contains(&module));
                steps.extend(own.map(|piece| Target::Piece(PieceId(*piece as u32))));
            }
            // Else a constructor, or a function of another package that is written like one of ours.
            if steps.is_empty() && !last(call).starts_with(char::is_uppercase) {
                reasons |= Reason::NotInGraph.bit();
            }
        } else {
            steps.push(Target::Outside(call.to_string()));
        }
    }
    Found { steps, reasons }
}

pub fn run(packages: &[String], forbidden: &Forbidden) -> Result<(), XtaskError> {
    if packages.is_empty() {
        return Err(XtaskError::new(super::USAGE));
    }
    let mut facts = super::facts_of(Path::new("."), forbidden, By::Text)?;
    let bodies = packages
        .iter()
        .map(|package| Ok((package.replace('-', "_"), mir::bodies(package)?)));
    let bodies = bodies.collect::<Result<Vec<_>, XtaskError>>()?;
    let types = Types::read(&bodies)?;
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (number, piece) in facts.pieces.iter().enumerate() {
        by_name
            .entry(last(&piece.path).to_string())
            .or_default()
            .push(number);
    }
    let by_name: HashMap<&str, Vec<usize>> = by_name
        .iter()
        .map(|(name, all)| (&name[..], all.clone()))
        .collect();

    let mut added: BTreeMap<usize, (Vec<Target>, u32)> = BTreeMap::new();
    let mut dropped: BTreeMap<&str, usize> = BTreeMap::new();
    for (package, bodies) in &bodies {
        let own = facts
            .pieces
            .iter()
            .filter(|piece| piece.package == *package);
        let own = own.filter_map(|piece| piece.path.trim_start_matches('<').split("::").nth(1));
        let ours: HashSet<_> = own
            .chain(facts.pieces.iter().map(|piece| &piece.package[..]))
            .collect();
        for body in bodies {
            let Some(piece) = mir::piece_of(&facts, &by_name, body) else {
                continue;
            };
            let entry = added.entry(piece).or_default();
            let mut kinds = 0;
            for call in &body.calls {
                let found = found(call, &facts, &by_name, &types, (package, &ours));
                entry.0.extend(found.steps);
                entry.1 |= found.reasons;
                if call.starts_with("drop of ") {
                    kinds |= found.reasons;
                }
            }
            for reason in Reason::in_bits(kinds) {
                *dropped.entry(reason.key()).or_default() += 1;
            }
            *dropped
                .entry(if kinds == 0 { "nothing" } else { "something" })
                .or_default() += 1;
        }
    }
    let judged: HashSet<usize> = added
        .keys()
        .copied()
        .filter(|piece| {
            let piece = &facts.pieces[*piece];
            !piece.is_test && matches!(piece.kind, PieceKind::Function | PieceKind::Method)
        })
        .collect();
    println!("bodies by what rustc drops in them: {dropped:?}");
    println!(
        "functions and methods with a body in the MIR, without tests: {}",
        judged.len()
    );

    let types_bits = Group::Types.bits() | Group::Values.bits();
    let now = spread(&facts, forbidden, &Guard::none(&facts));
    let settled = judged
        .iter()
        .filter(|piece| now.reach[**piece].verdict != Verdict::CannotTell)
        .count();
    println!("settled today: {settled}");

    for piece in 0..facts.pieces.len() {
        // A closure has no body of its own there, and what it does was counted for the function around it.
        let is_closure = facts.pieces[piece].kind == PieceKind::Closure
            && bodies
                .iter()
                .any(|(own, _)| *own == facts.pieces[piece].package);
        let known = added.remove(&piece);
        if known.is_none() && !is_closure {
            continue;
        }
        let (more, reasons) = known.unwrap_or_default();
        let one = &mut facts.pieces[piece];
        let (steps, gaps) = parts(&one.runs);
        let mut steps = steps.to_vec();
        steps.extend(more.into_iter().map(|to| Step {
            to,
            line: one.line,
            is_sure: true,
        }));
        let mut gaps: Vec<_> = gaps
            .iter()
            .filter(|gap| gap.reason.bit() & types_bits == 0)
            .cloned()
            .collect();
        gaps.extend(Reason::in_bits(reasons).map(|reason| Gap {
            reason,
            name: "rustc".into(),
            line: one.line,
        }));
        one.runs = Answer::new(steps, gaps);
    }
    let then = spread(&facts, forbidden, &Guard::none(&facts));
    let counts = |solved: u32| {
        judged
            .iter()
            .filter(|piece| {
                let reach = then.reach[**piece];
                reach.kinds != 0 || reach.reasons & !solved == 0
            })
            .count()
    };
    use Reason::*;
    let of = |reasons: &[Reason]| reasons.iter().fold(0, |bits, reason| bits | reason.bit());
    // Where rustc has no body, as in binaries, only ploke's own reasons are there.
    let elsewhere = of(&[
        Method, TraitItem, Operator, Deref, Coercion, Question, ForLoop, Await,
    ]);
    let works = [
        ("drops of known types", of(&[Drop])),
        ("std, with what it is given", of(&[StdNotRead])),
        ("drops of types of packages", of(&[PackageDrop])),
        ("drops of `dyn` and the like", of(&[HeldValue])),
        ("type parameters by caller", of(&[Parameter])),
        ("calls by `dyn` and pointers", of(&[Dyn, FunctionValue])),
        ("derived code read", of(&[Derived])),
        (
            "macros expanded",
            of(&[CodeMacro, ItemMacro, AttributeMacro]),
        ),
        (
            "code of packages read",
            of(&[PackageNotRead, Foreign, BuildScript]),
        ),
        ("names and links", Group::Graph.bits()),
    ];
    let all = works.iter().fold(elsewhere, |all, (_, bits)| all | bits);
    println!(
        "with the types of rustc: {}, and {} if types were also known in code without a body there",
        counts(0),
        counts(elsewhere)
    );
    println!("all of the work below: {}\n", counts(all));
    println!(
        "{:<34} {:>9} {:>9} {:>11}",
        "", "in order", "alone", "all but it"
    );
    let mut solved = elsewhere;
    for (name, bits) in works {
        solved |= bits;
        println!(
            "{name:<34} {:>9} {:>9} {:>11}",
            counts(solved),
            counts(elsewhere | bits),
            counts(all & !bits)
        );
    }
    Ok(())
}
