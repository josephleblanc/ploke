//! What has to hold for the record of the real `std` of the installed rustc. [`WHOLE`] is that record as ploke and
//! `with-std` keep it: from the cache of the user, and made from the source, the component `rust-src`, if it is not there.
//! So each test here runs in the suite, and fails and says so when the component is missing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use quote::ToTokens;

use super::super::super::ty::{Arg, Goal, TraitKey, TypeKey};
use super::super::{Code, Known, Step, StepArg, flat, known};
use super::*;
use crate::parser::bodies::UseKind;
use crate::parser::std_source::StdRecords;
use crate::resolve::{
    impls::impls_of_trees,
    type_resolution_v2::bodies::{How, Lead, LeadTo, resolve_types_and_bodies},
};

pub(in crate::resolve) static WHOLE: LazyLock<Arc<StdRecord>> = LazyLock::new(|| {
    let records =
        StdRecords::of_user().expect("`HOME` or `XDG_CACHE_HOME` says where the records are");
    let rustc = Path::new("rustc");
    let version = StdVersion::ask(rustc, None).expect("rustc says its version");
    let folder = records.folder().to_path_buf();
    let library = std::env::var_os("PLOKE_RUST_LIBRARY").map(PathBuf::from);
    let read = || StdSource::of_toolchain(rustc, &version, library);
    let record = StdRecord::load_or_make(&folder, &version, read)
        .unwrap_or_else(|error| panic!("no record of `std`: {error}"));
    Arc::new(record)
});

/// What stays open in the signatures of 1.101, how often, and why. Each place gives an open answer.
///
/// - `Code`, `VTable`: `extern { type Code; }`, a type that has no node.
/// - `pattern_type!`: a type that only the compiler can write.
/// - `Thin`: `trait Thin = Pointee<Metadata = ()>`, another name for a bound. "macro?" beside it: an item that is not read.
/// - "cannot be read": `Self::Cast<U>`, an associated type with parameters of its own.
/// - `object`, `addr2line`, `rustc_demangle`, `unwind`: packages that print a backtrace or unwind. They are not read, and no
///   public signature names them.
/// - `Endian`, `NativeEndian`: arguments of types of these packages. `EndianSlice<Endian>` can take a type or a
///   constant.
const MAY_STAY_OPEN: [(&str, usize); 25] = [
    ("name Code (not found)", 2),
    ("name Endian (other crate)", 6),
    ("name NativeEndian (other crate)", 3),
    ("name VTable (not found)", 2),
    ("name pattern_type! (macro)", 9),
    ("trait object::read::elf::FileHeader", 1),
    ("type addr2line::Context", 1),
    ("type addr2line::FrameIter", 1),
    ("type addr2line::Location", 1),
    ("type addr2line::SplitDwarfLoad", 1),
    ("type addr2line::gimli::Dwarf", 1),
    ("type addr2line::gimli::DwarfPackage", 2),
    ("type addr2line::gimli::Result", 1),
    ("type addr2line::gimli::read::EndianSlice", 6),
    ("type object::NativeEndian", 1),
    ("type object::elf::FileHeader64", 3),
    ("type object::read::StringTable", 1),
    ("type object::read::elf::SectionTable", 1),
    ("type rustc_demangle::Demangle", 1),
    ("type that cannot be read", 10),
    ("type unwind::_Unwind_Action", 2),
    ("type unwind::_Unwind_Context", 4),
    ("type unwind::_Unwind_Exception", 2),
    ("type unwind::_Unwind_Exception_Class", 2),
    ("type unwind::_Unwind_Reason_Code", 2),
];

/// The same for constants: those with a name, such as `[u8; IFNAMSIZ]`, and those that have to be worked out. ploke does not
/// know their values, and nobody outside can say that two of them are the same.
const CONSTANTS: [usize; 2] = [88, 608];

/// Something new here is a new gap, and something less makes the list shorter. Somebody has to look at both.
#[test]
fn only_what_is_listed_stays_open() {
    let open = WHOLE.open().iter().map(|(what, n)| (what.as_str(), *n));
    let is_constant = |(what, _): &(&str, usize)| what.ends_with("(constant)");
    let is_value = |(what, _): &(&str, usize)| *what == "constant that is worked out";
    let (constants, types): (Vec<_>, Vec<_>) = open.partition(|of| is_constant(of) || is_value(of));
    assert_eq!(types, MAY_STAY_OPEN);
    let (named, others): (Vec<_>, Vec<_>) = constants.into_iter().partition(is_constant);
    let count = |all: Vec<(&str, usize)>| all.iter().map(|(_, n)| n).sum::<usize>();
    assert_eq!([count(named), count(others)], CONSTANTS);
}

fn path_in_std(path: &str) -> Vec<String> {
    let names = ["std"].into_iter().chain(path.split("::"));
    names.map(str::to_string).collect()
}

/// The rules compare paths of `std` with texts. One that is not in the record is a rule that never applies.
#[test]
fn each_path_in_the_rules_is_in_the_record() {
    fn add(tokens: proc_macro2::TokenStream, found: &mut Vec<String>) {
        for token in tokens {
            match token {
                proc_macro2::TokenTree::Group(group) => add(group.stream(), found),
                proc_macro2::TokenTree::Literal(text) => {
                    let text = text.to_string();
                    let text = text.trim_matches('"');
                    let is_name = |name: &str| {
                        !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')
                    };
                    let starts_low = text.starts_with(|c: char| c.is_ascii_lowercase());
                    if starts_low && text.contains("::") && text.split("::").all(is_name) {
                        found.push(text.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    let mut paths = Vec::new();
    for text in [
        include_str!("../../solve.rs"),
        include_str!("../../operation.rs"),
        include_str!("../../drops.rs"),
        include_str!("../../handed.rs"),
        include_str!("../../given.rs"),
        include_str!("../../methods.rs"),
        include_str!("../../lower.rs"),
    ] {
        add(text.parse().expect("Rust"), &mut paths);
    }
    paths.sort();
    paths.dedup();
    assert!(paths.len() > 50, "{paths:?}");
    let known = &WHOLE.0;
    paths.retain(|path| {
        let full = path_in_std(path);
        let of_type = known.type_at(&full).map(|of| &of.path);
        let of_trait = known.trait_at(&full).map(|id| &known.trait_of(id).path);
        of_type.or(of_trait) != Some(path)
    });
    assert_eq!(paths, Vec::<String>::new());
}

/// The text of `item` with `std::` before the paths of `std_items.rs`.
fn with_std(item: &impl ToTokens) -> String {
    fn add(tokens: proc_macro2::TokenStream, text: &mut String) {
        let tokens: Vec<_> = tokens.into_iter().collect();
        for (at, token) in tokens.iter().enumerate() {
            let is_colon = |token: Option<&proc_macro2::TokenTree>| {
                token.is_some_and(|token| token.to_string() == ":")
            };
            match token {
                proc_macro2::TokenTree::Group(group) => {
                    let (open, close) = match group.delimiter() {
                        proc_macro2::Delimiter::Parenthesis => ("(", ")"),
                        proc_macro2::Delimiter::Brace => ("{", "}"),
                        proc_macro2::Delimiter::Bracket => ("[", "]"),
                        proc_macro2::Delimiter::None => ("", ""),
                    };
                    text.push_str(open);
                    add(group.stream(), text);
                    text.push_str(close);
                    text.push(' ');
                }
                proc_macro2::TokenTree::Punct(sign) => {
                    text.push(sign.as_char());
                    if sign.spacing() == proc_macro2::Spacing::Alone {
                        text.push(' ');
                    }
                }
                token => {
                    let word = token.to_string();
                    let is_first = !(at >= 2 && is_colon(tokens.get(at - 1)) && {
                        is_colon(tokens.get(at - 2))
                    });
                    let leads = is_colon(tokens.get(at + 1)) && is_colon(tokens.get(at + 2));
                    if is_first && leads && word.starts_with(|c: char| c.is_ascii_lowercase()) {
                        text.push_str("std::");
                    }
                    text.push_str(&word);
                    // `'a` is two tokens.
                    if word != "'" {
                        text.push(' ');
                    }
                }
            }
        }
    }
    let mut text = String::new();
    add(item.to_token_stream(), &mut text);
    text
}

/// `std_items.rs` was written by hand. Each trait, type, method, impl and associated type in it has to be in the source, too.
#[test]
fn each_line_of_the_list_follows_from_the_source() {
    let record = &WHOLE.0;
    let mut faults = Vec::new();
    for of in known().std().traits.iter() {
        let Some(id) = record.trait_at(&path_in_std(&of.path)) else {
            faults.push(format!("no trait `{}`", of.path));
            continue;
        };
        let names = of.methods.iter().map(|own| &own.name);
        for name in names.filter(|name| record.method(id, name).is_none()) {
            faults.push(format!("no method `{}::{name}`", of.path));
        }
        for name in of.assoc_names().filter(|name| !record.declares(id, name)) {
            faults.push(format!("no type `{}::{name}`", of.path));
        }
    }
    for of in known().std().types.iter() {
        if record.type_at(&path_in_std(&of.path)).is_none() {
            faults.push(format!("no type `{}`", of.path));
        }
    }

    let mut items = Vec::new();
    let file = syn::parse_file(include_str!("../../std_items.rs")).expect("Rust");
    flat(file.items, "", &mut items);
    let impls = items.into_iter().filter_map(|(_, item)| match item {
        syn::Item::Impl(node) => Some(node),
        _ => None,
    });
    let impls: Vec<_> = impls.collect();
    assert!(impls.len() > 1000);
    let mut open = 0;
    let mut library = String::new();
    for (at, node) in impls.iter().enumerate() {
        let params = node.generics.params.iter().map(with_std);
        let params = params.collect::<Vec<_>>().join(", ");
        let own = match with_std(&node.self_ty) {
            several if several.contains('+') => format!("({several})"),
            own => own,
        };
        let of_trait = with_std(&node.trait_.as_ref().expect("an impl of a trait").1);
        let mut asks = vec![format!("{own}: {of_trait}")];
        let written = node.generics.where_clause.iter();
        asks.extend(written.flat_map(|all| all.predicates.iter().map(with_std)));
        // The list leaves out what always holds.
        if of_trait.starts_with("std::ops :: Fn") && node.generics.params.len() == 2 {
            asks.push("A: std::marker::Tuple".to_string());
        }
        let types = node.items.iter().filter_map(|item| match item {
            syn::ImplItem::Type(item) => Some(item),
            _ => None,
        });
        let values = types.enumerate().map(|(n, item)| {
            let (name, ty) = (&item.ident, with_std(&item.ty));
            format!(", a{n}: *const <{own} as {of_trait}>::{name}, b{n}: *const {ty}")
        });
        library += &format!(
            "fn row{at}<{params}>(x: *const {own}{}) where {} {{}}\n",
            values.collect::<String>().replace("Self ", &own),
            asks.join(", ")
        );
    }

    with_types_and(("2021", &WHOLE), &library, &[], |of_std, _| {
        let rows = of_std.functions.values();
        let mut rows: Vec<_> = rows
            .filter_map(|node| {
                let at: usize = node.name.strip_prefix("row")?.parse().ok()?;
                Some((at, *node))
            })
            .collect();
        rows.sort_by_key(|(at, _)| *at);
        assert_eq!(rows.len(), impls.len());
        for (at, node) in rows {
            let imple: &syn::ItemImpl = &impls[at];
            let header = with_std(&syn::ItemImpl {
                items: Vec::new(),
                ..imple.clone()
            });
            let site = of_std.site(CodeOwner::Function(node.id)).expect("a site");
            let ty = |at: usize| {
                let ty = of_std.type_at(&site, node.parameters[at].type_id);
                match ty.expect("a type") {
                    Ty::Pointer(_, inner) => *inner,
                    other => panic!("{other:?}"),
                }
            };
            let own = ty(0);
            let (negative, path, _) = imple.trait_.as_ref().expect("an impl of a trait");
            let path = path.segments.iter().map(|part| part.ident.to_string());
            let path = path.collect::<Vec<_>>().join("::");
            let Some(id) = record.trait_at(&path_in_std(&path)) else {
                continue;
            };
            let is_asked = |goal: &&Goal| match goal {
                Goal::Has(ty, of) => *ty == own && of.key == TraitKey::Std(id),
                _ => false,
            };
            // It is asked, so it must not be known.
            let mut given = site.known().to_vec();
            let Some(place) = given.iter().position(|goal| is_asked(&goal)) else {
                faults.push(format!("cannot ask: {header}"));
                continue;
            };
            let goal = given.remove(place);
            // Nor what follows from it: `Pin<P>: DerefMut` also says `Pin<P>: Deref`.
            if !matches!(own, Ty::Param(_)) {
                given.retain(|goal| !matches!(goal, Goal::Has(ty, _) if *ty == own));
            }
            let found = of_std.hold(&given, &[goal]).expect("an answer");
            // `impl_default!` counts the lengths down in a macro.
            let can_be_open =
                path == "default::Default" && matches!(own, Ty::Array(..)) && found.is_err();
            open += usize::from(can_be_open);
            if !can_be_open && found != Ok(negative.is_none()) {
                let found = found.map_err(|gaps| of_std.reason(&gaps[0]));
                faults.push(format!("{found:?}: {header}"));
                continue;
            }
            for at in (1..node.parameters.len()).step_by(2) {
                let is = of_std.normal(&given, &ty(at)).expect("a type");
                let ploke_core::Answer::All(is) = is else {
                    panic!("{is:?} has a gap");
                };
                let (is, listed) = (of_std.text(&is), of_std.text(&ty(at + 1)));
                if is != listed {
                    faults.push(format!("{is}, not {listed}: {header}"));
                }
            }
        }
    });
    assert!(
        faults.is_empty(),
        "{}:\n{}",
        faults.len(),
        faults.join("\n")
    );
    assert_eq!(
        open, 32,
        "lines about which the source leaves something open"
    );
}

/// How many impls each type has of each trait, by their paths.
fn impls_by_type(of: &Known) -> BTreeMap<(&str, &str), usize> {
    let mut found = BTreeMap::new();
    for own in of.std().impls.iter() {
        let of_trait = own.of_trait.as_ref().map(|of_trait| &of_trait.key);
        if let (Some(TraitKey::Std(of_trait)), Ty::Item(TypeKey::Std(ty), _)) =
            (of_trait, &own.self_type)
        {
            let paths = (
                of.trait_of(*of_trait).std_path(),
                of.type_of(*ty).std_path(),
            );
            *found.entry(paths).or_default() += 1;
        }
    }
    found
}

/// Where the source has one impl, that one is meant, and says what is not known yet. Written once for each number, as in
/// `Range<u8>` and `Range<u16>`, several could be, and a number in the code would fall back to `i32`.
#[test]
fn the_list_has_no_impl_in_more_pieces_than_the_source() {
    let whole = impls_by_type(&WHOLE.0);
    let mut listed = impls_by_type(known());
    assert!(listed.len() > 400, "{}", listed.len());
    // One impl is in no pieces. The source has none by this name where the compiler says it by itself, as `Send` for `Box`.
    listed.retain(|paths, count| *count > whole.get(paths).copied().unwrap_or(0).max(1));
    assert_eq!(listed, BTreeMap::new());
}

const CODE: &str = "
use std::fmt;
use std::mem::MaybeUninit;
pub struct Edge<E> { pub weight: Option<E>, pub next: [usize; 2] }
pub struct Edges<'a, E> { edges: &'a [Edge<E>], next: [usize; 2], pairs: Vec<(E, u8)> }
pub struct Buffer<'a> { buf: &'a mut [MaybeUninit<u8>], filled: usize }
impl<'a, E> Edges<'a, E> {
    fn edges(&mut self) {
        let i = self.next[0];
        let got = self.edges.get(i);
        if let Some(Edge { weight, next }) = self.edges.get(i) { let first = next[0]; }
        if let Some((value, small)) = self.pairs.get(i) {}
    }
}
impl<'a> Buffer<'a> {
    fn filled(&self) { let filled = &self.buf[..self.filled]; let own = &*self.buf; let part = &own[..self.filled]; }
}
const TEXT: &str = \"text\";
impl fmt::Display for Buffer<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { let shown = TEXT.fmt(f); shown }
}
fn small<T: Into<f32>>(x: T) -> T { x }
fn large<T: Into<f64>>(x: T) -> T { x }
fn floats() { let a = small(0.5); let b = large(0.5); let c = 0.5; let d = small(c); let e = [small(0.5), 0.5]; }
fn numbers(n: u64) { let tried = usize::try_from(n); let small = [1u64].iter().map(|n| usize::try_from(*n).ok()); }
fn closures(names: &[String], edges: Vec<Edge<u8>>) {
    let most = names.iter().map(|name| name.len()).filter(|len| *len > 2).max();
    let found = edges.iter().find(|edge| edge.weight.is_some()).and_then(|edge| edge.weight);
    let sum = edges.into_iter().fold(0u32, |sum, edge| sum + edge.next.len() as u32);
    let first = names.first().ok_or_else(|| 5u8).map_err(|error| error as u16);
    let mut sorted: Vec<_> = names.iter().enumerate().map(|(at, name)| (name.as_str(), at)).collect();
    sorted.sort_by_key(|(name, at)| *at);
    let has = sorted.iter().any(|(name, _)| name.is_empty());
}
fn is_long(name: &&String) -> bool { true }
fn functions(names: &[String], words: &str) {
    let most = names.iter().map(String::len).max();
    let texts: Vec<String> = names.iter().map(String::as_str).map(str::to_string).collect();
    let owned = words.split(' ').map(String::from).next();
    let some = names.first().map(Some);
    let boxed = names.first().cloned().map(Box::new);
    let long = names.iter().filter(|name| true).find(is_long);
    let list = names.first().map(ToString::to_string).unwrap_or_else(String::new);
    let digits = words.chars().filter(char::is_ascii_digit).count();
    let number = words.parse::<u8>().map_err(Some).ok().unwrap_or_else(Default::default);
}
";

/// `text` with `E`, the only parameter in [`CODE`], in place of its ID.
fn with_param(text: &str) -> String {
    let mut parts = text.split("AnyNodeId::GenericParam(");
    let first = parts.next().unwrap_or_default().to_string();
    parts.fold(first, |before, part| {
        let after = part.split_once(')').expect("an ID").1;
        before + "E" + after
    })
}

/// The types of the names in code. What a closure captures is still open.
#[test]
fn names_in_code_have_the_types_of_the_record() {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::create_dir(folder.path().join("src")).expect("a folder");
    let manifest = "[package]\nname = \"ask\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    std::fs::write(folder.path().join("Cargo.toml"), manifest).expect("a file");
    std::fs::write(folder.path().join("src/lib.rs"), CODE).expect("a file");
    let mut output = try_run_phases_and_merge(folder.path()).expect("a package");
    let mut graph = output.extract_merged_graph().expect("a graph");
    let trees = output.extract_module_trees();
    read_with(&mut graph, &WHOLE);
    let impls = impls_of_trees(&graph, &trees).expect("impls").remove(0);
    let (_, code) = resolve_types_and_bodies(&graph, &trees).expect("the code");
    let mut found = Vec::new();
    for report in &code.bodies {
        let params = report.code.params.len();
        for (id, local) in report.code.locals.iter().skip(params) {
            let ty = match report.types.local(report.code, id) {
                ploke_core::Answer::All(ty) => with_param(&impls.text(&ty)),
                ploke_core::Answer::AtLeast(more) => format!("{:?}", more.gaps()),
            };
            found.push(format!("{}: {ty}", report.code.text(local.name)));
        }
    }
    let wanted = [
        "i: usize",
        "got: std::option::Option<&Edge<E>>",
        "weight: &std::option::Option<E>",
        "next: &[usize; 2]",
        "first: usize",
        "value: &E",
        "small: &u8",
        "filled: &[std::mem::MaybeUninit<u8>]",
        "own: &[std::mem::MaybeUninit<u8>]",
        "part: &[std::mem::MaybeUninit<u8>]",
        "shown: std::result::Result<(), std::fmt::Error>",
        // `calculate_fallback_to_f32`, `rustc_hir_typeck/src/fallback.rs`
        "a: f32",
        "b: f64",
        "c: f32",
        "d: f32",
        "e: [f32; 2]",
        "tried: std::result::Result<usize, std::num::TryFromIntError>",
        "n: &u64",
        "small: std::iter::Map<std::slice::Iter<u64>, {closure(&u64) -> std::option::Option<usize>}>",
        "name: &std::string::String",
        "len: &usize",
        "most: std::option::Option<usize>",
        "edge: &&Edge<u8>",
        "edge: &Edge<u8>",
        "found: std::option::Option<u8>",
        "sum: u32",
        "edge: Edge<u8>",
        "sum: u32",
        "error: u8",
        "first: std::result::Result<&std::string::String, u16>",
        "at: usize",
        "name: &std::string::String",
        "sorted: std::vec::Vec<(&str, usize), std::alloc::Global>",
        "name: &&str",
        "at: &usize",
        "name: &&str",
        "has: bool",
        "most: std::option::Option<usize>",
        "texts: std::vec::Vec<std::string::String, std::alloc::Global>",
        "owned: std::option::Option<std::string::String>",
        "some: std::option::Option<std::option::Option<&std::string::String>>",
        "boxed: std::option::Option<std::boxed::Box<std::string::String, std::alloc::Global>>",
        "name: &&std::string::String",
        "long: std::option::Option<&std::string::String>",
        "list: std::string::String",
        "digits: usize",
        "number: u8",
    ];
    assert_eq!(found, wanted);
}

/// The traits that all scalars have.
const SCALAR: [&str; 6] = [
    "clone::Clone",
    "cmp::Ord",
    "cmp::PartialEq",
    "cmp::PartialOrd",
    "default::Default",
    "hash::Hash",
];

/// What the record says runs nothing, by trait and type: of the traits in [`SCALAR`], for types of the language.
fn quiet() -> BTreeMap<(String, String), Vec<&'static str>> {
    let known = WHOLE.0.std();
    let mut found: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (def, items) in known.impls.iter().zip(known.items.iter()) {
        let Some(TraitKey::Std(of_trait)) = def.of_trait.as_ref().map(|of| &of.key) else {
            continue;
        };
        let is_of_language = match &def.self_type {
            Ty::Builtin(_) | Ty::Never | Ty::Reference(false, _) => true,
            Ty::Tuple(parts) => parts.is_empty(),
            _ => false,
        };
        let path = WHOLE.0.trait_of(*of_trait).std_path();
        if !is_of_language || !SCALAR.contains(&path) {
            continue;
        }
        let named = |ty: &Ty| match ty {
            Ty::Builtin(name) => name.to_string(),
            Ty::Never => "!".to_string(),
            Ty::Tuple(parts) if parts.is_empty() => "()".to_string(),
            Ty::Param(_) => "u8".to_string(),
            Ty::Slice(_) => "[u8]".to_string(),
            Ty::Item(TypeKey::Std(id), _) => format!("std::{}", WHOLE.0.type_of(*id).std_path()),
            other => panic!("{other:?}"),
        };
        for own in items
            .methods
            .iter()
            .filter(|own| own.code == Code::Steps(Vec::new()))
        {
            let ty = match &def.self_type {
                Ty::Reference(false, inner) => format!("&{}", named(inner)),
                ty => named(ty),
            };
            let of_trait = WHOLE.0.trait_of(*of_trait).std_path().to_string();
            found.entry((of_trait, ty)).or_default().push(&own.name[..]);
        }
    }
    found
}

/// Each group of types, and what runs nothing for it. What is missing calls something: an intrinsic for `cmp` of a number, the
/// `Hasher` for `hash`, or `std` for `cmp` of a `bool`.
#[test]
fn what_scalars_run_is_read_from_their_code() {
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for ((of_trait, ty), names) in quiet() {
        let names = format!("{of_trait}: {}", names.join(" "));
        groups.entry(names).or_default().push(ty);
    }
    let groups = groups.iter();
    let found = groups.map(|(names, types)| format!("{names} | {}", types.join(" ")));
    let floats = "f128 f16 f32 f64";
    let signed = "i128 i16 i32 i64 i8 isize";
    let unsigned = "u128 u16 u32 u64 u8 usize";
    let all = format!("bool char {floats} {signed} {unsigned}");
    let order = "lt le gt ge __chaining_less __chaining_greater";
    let wanted = [
        format!("clone::Clone: clone | ! &u8 {all}"),
        "cmp::Ord: cmp | ! ()".to_string(),
        "cmp::PartialEq: eq | !".to_string(),
        format!("cmp::PartialEq: eq ne | () {all}"),
        format!("cmp::PartialOrd: {order} | bool char {signed} {unsigned}"),
        "cmp::PartialOrd: partial_cmp | ! ()".to_string(),
        format!("cmp::PartialOrd: partial_cmp {order} | {floats}"),
        format!("default::Default: default | &[u8] &std::ffi::CStr &str () {all}"),
        "hash::Hash: hash | ! ()".to_string(),
    ];
    assert_eq!(found.collect::<Vec<_>>(), wanted);
}

/// rustc makes the code for all of these in one package. If one of them called or dropped something, that would be there too.
#[test]
fn rustc_makes_nothing_else_for_what_runs_nothing() {
    let quiet = quiet();
    let mut names = Vec::new();
    for ((of_trait, ty), methods) in &quiet {
        names.extend(methods.iter().map(|name| match *name {
            "hash" => format!("<{ty} as std::{of_trait}>::hash::<Own>"),
            name => format!("<{ty} as std::{of_trait}>::{name}"),
        }));
    }
    let values = names.iter().map(|name| format!("{name} as *const ()"));
    let code = format!(
        "#![feature(f16, f128, partial_ord_chaining_methods, core_intrinsics)]\n#![allow(warnings)]\n\
         pub struct Own; impl std::hash::Hasher for Own {{ fn finish(&self) -> u64 {{ 0 }} fn write(&mut self, _: &[u8]) {{}} }}\n\
         pub fn all() -> [*const (); {}] {{ [{}] }}",
        names.len(),
        values.collect::<Vec<_>>().join(",\n")
    );
    let folder = tempfile::tempdir().expect("a folder");
    let file = folder.path().join("lib.rs");
    std::fs::write(&file, code).expect("source");
    let output = std::process::Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "-Zprint-mono-items=yes",
        ])
        .args(["-Zinline-mir=no", "-Copt-level=0"])
        .env("RUSTC_BOOTSTRAP", "1")
        .current_dir(folder.path())
        .arg(&file)
        .output()
        .expect("rustc runs");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    let made = String::from_utf8_lossy(&output.stdout);
    let made = made.lines().filter_map(|line| {
        let item = line.strip_prefix("MONO_ITEM ")?;
        Some(item.split(" @@ ").next().unwrap_or(item).to_string())
    });
    // `fn <u8 as std::clone::Clone>::clone` or `fn std::cmp::impls::<impl std::cmp::Ord for !>::cmp`
    let is_asked = |item: &String| {
        let asked = quiet.keys().any(|(of_trait, _)| {
            item.contains(&format!(" as std::{of_trait}"))
                || item.contains(&format!("<impl std::{of_trait}"))
        });
        asked && !item.contains("<Own as")
    };
    let (asked, mut other): (Vec<_>, Vec<_>) = made.partition(is_asked);
    other.sort();
    let own = ["finish", "write"].map(|name| format!("fn <Own as std::hash::Hasher>::{name}"));
    assert_eq!(other, [&own[..], &["fn all".to_string()]].concat());
    assert_eq!(asked.len(), names.len(), "{asked:#?}");
}

/// What each use of a trait leads to: `quiet` if its code runs nothing else.
#[test]
fn code_that_runs_only_what_scalars_have_is_known() {
    let quiet = [
        ("fn a(x: &u8) { x.clone(); }", "clone::Clone::clone"),
        ("fn a(x: &u8) { Clone::clone(x); }", "clone::Clone::clone"),
        (
            "fn a(x: &u8) { <u8 as Clone>::clone(x); }",
            "clone::Clone::clone",
        ),
        ("fn a(x: &u8) { u8::clone(x); }", "clone::Clone::clone"),
        ("fn a(x: &()) { Clone::clone(x); }", "clone::Clone::clone"),
        // That of the reference, and not ours.
        ("fn a(x: &&Own) { x.clone(); }", "clone::Clone::clone"),
        (
            "fn a<T>(x: &&T) { Clone::clone(x); }",
            "clone::Clone::clone",
        ),
        (
            "fn a() { let f = <u8 as Clone>::clone; }",
            "clone::Clone::clone",
        ),
        (
            "fn a() { let _: usize = Default::default(); }",
            "default::Default::default",
        ),
        ("fn a() { i8::default(); }", "default::Default::default"),
        ("fn a() { <()>::default(); }", "default::Default::default"),
        ("fn a(x: u8, y: u8) { x.eq(&y); }", "cmp::PartialEq::eq"),
        (
            "fn a(x: u8, y: u8) { PartialEq::ne(&x, &y); }",
            "cmp::PartialEq::ne",
        ),
        ("fn a() { ().eq(&()); }", "cmp::PartialEq::eq"),
        (
            "fn a() { PartialOrd::lt(&1.0f64, &2.0); }",
            "cmp::PartialOrd::lt",
        ),
        ("fn a() { 'a'.ge(&'b'); }", "cmp::PartialOrd::ge"),
        // Its code makes a `Some` or `None`.
        (
            "fn a(x: f64, y: f64) { x.partial_cmp(&y); }",
            "cmp::PartialOrd::partial_cmp",
        ),
        (
            "fn a() { ().partial_cmp(&()); }",
            "cmp::PartialOrd::partial_cmp",
        ),
        (
            "fn a(o: &mut Own) { Hash::hash(&(), o); }",
            "hash::Hash::hash",
        ),
    ];
    for (code, path) in quiet {
        assert_eq!(
            leads_with_std(code),
            [format!("quiet std::{path}")],
            "{code}"
        );
    }
    let other = [
        // Our impl.
        ("fn a(x: &Own) { x.clone(); }", "here"),
        ("fn a(x: &&Own) { Own::clone(x); }", "here"),
        ("fn a(x: u16, o: &Own) { PartialEq::eq(&x, o); }", "here"),
        // Only the argument says which one: ours, and that of `std`.
        ("fn a(x: u16, o: &Own) { x.eq(o); }", "here"),
        (
            "fn a(x: u16, y: u16) { x.eq(&y); }",
            "quiet std::cmp::PartialEq::eq",
        ),
        // That of the trait, which calls our `eq`.
        (
            "fn a(x: u16, o: &Own) { x.ne(o); }",
            "quiet std::cmp::PartialEq::ne, here",
        ),
        // Each of these runs or can run one of ours. What rustc makes for them is in `super::steps`.
        (
            "fn a<T: Clone>(x: &T) { x.clone(); }",
            "any std::clone::Clone::clone",
        ),
        (
            "fn a(x: &Own) { PartialEq::eq(&x, &x); }",
            "quiet std::cmp::PartialEq::eq, here",
        ),
        (
            "fn a(x: &((), Own)) { x.clone(); }",
            "quiet std::clone::Clone::clone, here",
        ),
        (
            "fn a(x: &[Own; 1]) { x.clone(); }",
            "std::clone::Clone::clone",
        ),
        (
            "fn a(x: u8, o: &mut Own) { x.hash(o); }",
            "quiet std::hash::Hash::hash, quiet std::hash::Hasher::write_u8, here",
        ),
        (
            "fn a<H: Hasher>(x: u8, o: &mut H) { x.hash(o); }",
            "std::hash::Hash::hash",
        ),
        // Of an intrinsic, of more of `std`, and of a method that the impl leaves out.
        ("fn a(x: u8, y: u8) { x.cmp(&y); }", "std::cmp::Ord::cmp"),
        (
            "fn a(x: bool, y: bool) { x.cmp(&y); }",
            "std::cmp::Ord::cmp",
        ),
        (
            "fn a(x: i8, y: i8) { x.partial_cmp(&y); }",
            "std::cmp::PartialOrd::partial_cmp",
        ),
        ("fn a(x: char, y: char) { x.max(y); }", "std::cmp::Ord::max"),
        (
            "fn a(x: &mut u8, y: &u8) { x.clone_from(y); }",
            "quiet std::clone::Clone::clone_from, quiet std::clone::Clone::clone",
        ),
        (
            "fn a(x: &mut (), y: &()) { x.clone_from(y); }",
            "std::clone::Clone::clone_from",
        ),
    ];
    let found = other.map(|(code, _)| (code, leads_with_std(code).join(", ")));
    assert_eq!(
        found,
        other.map(|(code, expected)| (code, expected.to_string()))
    );
}

/// What the calls and values in `code` lead to, read with the record of the real `std`.
fn leads_with_std(code: &str) -> Vec<String> {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::create_dir(folder.path().join("src")).expect("a folder");
    let manifest = "[package]\nname = \"ask\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
    std::fs::write(folder.path().join("Cargo.toml"), manifest).expect("a file");
    let own = "use std::hash::{Hash, Hasher}; pub struct Own;
        impl Clone for Own { fn clone(&self) -> Own { loop {} } }
        impl PartialEq for Own { fn eq(&self, _: &Own) -> bool { true } }
        impl PartialEq<Own> for u16 { fn eq(&self, _: &Own) -> bool { true } }
        impl Hasher for Own { fn finish(&self) -> u64 { 0 } fn write(&mut self, _: &[u8]) {} }";
    std::fs::write(folder.path().join("src/lib.rs"), format!("{own}\n{code}")).expect("a file");
    let mut output = try_run_phases_and_merge(folder.path()).expect("a package");
    let mut graph = output.extract_merged_graph().expect("a graph");
    let trees = output.extract_module_trees();
    read_with(&mut graph, &WHOLE);
    let (_, all) = resolve_types_and_bodies(&graph, &trees).expect("the code");
    let uses = all.bodies.iter().flat_map(|body| &body.uses);
    let uses = uses.filter(|one| {
        let kinds = [UseKind::Call, UseKind::MethodCall, UseKind::Value];
        kinds.contains(&one.kind)
    });
    let shown = |lead: &Lead| match (lead.how, &lead.to) {
        (How::One, LeadTo::Item(_)) => "here".to_string(),
        (How::One, LeadTo::Outside(path)) => path.join("::"),
        (How::Quiet, LeadTo::Outside(path)) => format!("quiet {}", path.join("::")),
        (How::AnyImpl, LeadTo::Outside(path)) => format!("any {}", path.join("::")),
        other => format!("{other:?}"),
    };
    uses.map(|one| match &one.leads {
        Answer::All(leads) if !leads.is_empty() => {
            leads.iter().map(shown).collect::<Vec<_>>().join(", ")
        }
        open => format!("{open:?}"),
    })
    .collect()
}

/// What the closures in the steps of `std` hold, each kind with how many there are. A closure drops what it holds, wherever
/// it is dropped, so a closure of `std` that holds a `T` by value asks our call for the drop of that `T`: `tests/closures.rs`
/// has each side, with a `std` of a few items. In 1.101 every closure that is read holds a reference at most, which drops
/// nothing. The functions whose closure holds a `T` by value, such as `Option::get_or_insert` and `Iterator::eq_by`, are not
/// read: for an `unsafe` block, or a function inside of their code. Something here that holds more is a new case to judge.
#[test]
fn a_closure_in_the_steps_of_std_holds_a_reference_at_most() {
    let mut closures: BTreeMap<String, (Vec<String>, Vec<String>)> = BTreeMap::new();
    with_code(("2021", &WHOLE), "", &[], |impls, _, _| {
        let record = impls.links.known;
        let text = |ty: &Ty| impls.text(ty);
        fn shown(text: &dyn Fn(&Ty) -> String, arg: &StepArg) -> String {
            match arg {
                StepArg::Is(Arg::Type(ty)) => text(ty),
                StepArg::Is(Arg::Const(value)) => format!("{value:?}"),
                StepArg::Is(Arg::Open(_)) => "?".to_string(),
                StepArg::Function => "fn".to_string(),
                StepArg::Closure(held) => format!(
                    "closure([{}])",
                    held.iter()
                        .map(|arg| shown(text, arg))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            }
        }
        let mut add = |key: String, steps: &[Step]| {
            for step in steps {
                let Step::Call(_, args) = step else { continue };
                for arg in args {
                    let StepArg::Closure(held) = arg else {
                        continue;
                    };
                    let by_value: Vec<String> = StepArg::held_types(held)
                        .iter()
                        .filter(|ty| !matches!(ty, Ty::Reference(..)))
                        .map(|ty| format!("Drop({})", text(ty)))
                        .collect();
                    let entry = closures.entry(key.clone()).or_default();
                    entry.0.push(shown(&text, arg));
                    entry.1.extend(by_value);
                }
            }
        };
        for (def, items) in record.std().impls.iter().zip(record.std().items.iter()) {
            for own in items.methods.iter() {
                if let Code::Steps(steps) = &own.code {
                    add(format!("{}::{}", text(&def.self_type), own.name), steps);
                }
            }
        }
        for (_, path, own) in record.std().functions.iter() {
            if let Code::Steps(steps) = &own.code {
                add(path.clone(), steps);
            }
        }
    });
    // The rule: what is held by value is dropped somewhere, and is asked of our call.
    let by_value: Vec<String> = closures
        .iter()
        .filter(|(_, (_, by_value))| !by_value.is_empty())
        .map(|(key, (_, by_value))| format!("{key}: {}", by_value.join(", ")))
        .collect();
    assert!(by_value.is_empty(), "{by_value:#?}");
    // What 1.101 has. Something new here is a new case, and something less makes the list shorter.
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for shown in closures.values().flat_map(|(own, _)| own.iter()) {
        *kinds.entry(shown.clone()).or_default() += 1;
    }
    assert_eq!(
        kinds,
        [
            ("closure([])".to_string(), 28),
            ("closure([&char])".to_string(), 2),
            ("closure([&mut F])".to_string(), 14),
            ("closure([&mut std::fmt::Formatter])".to_string(), 3),
            ("closure([&mut &[u8]])".to_string(), 1),
            (
                "closure([&core::slice::iter::GenericSplitN<I>])".to_string(),
                1
            ),
        ]
        .into_iter()
        .collect()
    );
}

/// What a function of `std` says of a struct of `std` with a `T` in it, of a function handed on by name, and of the functions
/// with an `unsafe` block. A struct is dropped as its `T`, a question to our call; a function named as a value holds nothing
/// (`StepArg::Function`); what is not read makes the call stay open.
#[test]
fn a_struct_of_std_with_a_t_is_dropped_as_that_t() {
    /// The keys asked: the type of the impl, two colons, and the name of the method.
    const ASKED: [&str; 10] = [
        "std::option::Option<T>::map",
        "std::option::Option<T>::and",
        "std::result::Result<T, E>::ok",
        "std::option::Option<&T>::cloned",
        "std::option::Option<T>::as_deref",
        "std::result::Result<&T, E>::cloned",
        "std::option::Option<T>::get_or_insert",
        "std::option::Option<T>::insert",
        "std::option::Option<T>::take",
        "std::option::Option<T>::replace",
    ];
    let mut found: BTreeMap<&str, Option<String>> = ASKED.iter().map(|key| (*key, None)).collect();
    with_code(("2021", &WHOLE), "", &[], |impls, _, _| {
        let record = impls.links.known;
        let text = |ty: &Ty| impls.text(ty);
        fn shown_arg(text: &dyn Fn(&Ty) -> String, arg: &StepArg) -> String {
            match arg {
                StepArg::Is(Arg::Type(ty)) => text(ty),
                StepArg::Is(Arg::Const(value)) => format!("{value:?}"),
                StepArg::Is(Arg::Open(_)) => "?".to_string(),
                StepArg::Function => "fn".to_string(),
                StepArg::Closure(held) => format!(
                    "closure([{}])",
                    held.iter()
                        .map(|arg| shown_arg(text, arg))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            }
        }
        for (def, items) in record.std().impls.iter().zip(record.std().items.iter()) {
            for own in items.methods.iter() {
                let key = format!("{}::{}", text(&def.self_type), own.name);
                let Some(asked) = found.get_mut(key.as_str()) else {
                    continue;
                };
                let Code::Steps(steps) = &own.code else {
                    continue;
                };
                let mut lines: Vec<String> = steps
                    .iter()
                    .map(|step| match step {
                        Step::Call(item, args) => format!(
                            "Call({}, [{}])",
                            record.text_of_item(*item, &text),
                            args.iter()
                                .map(|arg| shown_arg(&text, arg))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        Step::Value(ty) => format!("Value({})", text(ty)),
                        Step::Drop(ty) => format!("Drop({})", text(ty)),
                        Step::DropGiven(ty) => format!("DropGiven({})", text(ty)),
                    })
                    .collect();
                lines.sort();
                *asked = Some(lines.join(" | "));
            }
        }
    });
    // `Some(x)` with a `T` of ours in it: whoever gets it drops that `T`.
    assert_eq!(
        found["std::option::Option<T>::map"].as_deref(),
        Some(
            "Drop(F) | Drop(U) | Drop(std::option::Option<T>) | DropGiven(std::option::Option<U>) | Value(F)"
        )
    );
    assert_eq!(
        found["std::option::Option<T>::and"].as_deref(),
        Some(
            "Drop(std::option::Option<T>) | Drop(std::option::Option<U>) | DropGiven(std::option::Option<U>)"
        )
    );
    assert_eq!(
        found["std::result::Result<T, E>::ok"].as_deref(),
        Some("Drop(std::result::Result<T, E>) | DropGiven(std::option::Option<T>)")
    );
    // A function handed on by name holds nothing: `map(T::clone)`, `map(Deref::deref)`.
    assert_eq!(
        found["std::option::Option<&T>::cloned"].as_deref(),
        Some(
            "Call(<std::option::Option<T>>::map, [&T, T, fn]) | Call(clone::Clone::clone, [T]) | DropGiven(std::option::Option<T>)"
        )
    );
    assert_eq!(
        found["std::option::Option<T>::as_deref"].as_deref(),
        Some(
            "Call(<std::option::Option<T>>::as_ref, [T]) | Call(<std::option::Option<T>>::map, [&T, &<T as std::ops::Deref>::Target, fn]) | Call(ops::Deref::deref, [T])"
        )
    );
    // A closure that holds nothing.
    assert_eq!(
        found["std::result::Result<&T, E>::cloned"].as_deref(),
        Some(
            "Call(<std::result::Result<T, E>>::map, [&T, E, T, closure([])]) | Call(clone::Clone::clone, [T]) | Drop(std::result::Result<&T, E>) | DropGiven(T) | DropGiven(std::result::Result<T, E>)"
        )
    );
    // Not read, for an `unsafe` block: the call stays open (`tests/steps.rs`, `OPEN`).
    for key in &ASKED[6..] {
        assert_eq!(found[*key], None, "{key}");
    }
}
