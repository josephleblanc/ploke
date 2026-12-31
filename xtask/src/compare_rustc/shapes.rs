//! Questions about small modules that are made up: traits, types and impls that ask for each other in ways that are rare
//! in packages.
//!
//! Each module is drawn from numbers that a seed decides, so a run can be repeated. An item that rustc refuses is taken out
//! until the rest compiles.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;

use itertools::Itertools;

use super::asked::{self, Around, Counts, Kind, Question};
use super::impls::SECONDS;
use super::inside::Dice;
use super::{XtaskError, failed};

/// The questions about one module.
const EACH: usize = 30;

const DERIVES: [&str; 4] = [
    "",
    "#[derive(Clone)] ",
    "#[derive(Clone,Copy)] ",
    "#[derive(Clone,PartialEq,Eq,Debug,Default)] ",
];

const NAMES: [&str; 15] = [
    "S0", "S1", "S2", "G0", "G1", "G2", "N0", "A0", "A1", "A2", "B0", "B1", "O0", "O1", "P0",
];

/// What a type has in it. Some lead back to themselves, none has endless size.
const FIELDS: [&str; 12] = [
    "u8",
    "String",
    "*const S0",
    "::std::vec::Vec<S0>",
    "::std::option::Option<::std::boxed::Box<S1>>",
    "::std::boxed::Box<(S0, S1)>",
    "::std::vec::Vec<G0<S2>>",
    "fn(S0) -> S1",
    "::std::cell::Cell<u8>",
    "::std::rc::Rc<S1>",
    "::std::sync::Arc<G0<S0>>",
    "::std::boxed::Box<dyn A0>",
];

const OPEN_FIELDS: [&str; 8] = [
    "T",
    "U",
    "*mut T",
    "G0<U>",
    "::std::vec::Vec<G1<T, U>>",
    "::std::boxed::Box<G1<U, T>>",
    "&'static [T]",
    "fn(T) -> U",
];

/// Traits without an associated type. `{}` is a type.
const TRAITS: [&str; 13] = [
    "A0",
    "A1",
    "A2",
    "A0",
    "A1",
    "B0<{}>",
    "B0<{}>",
    "B1<{}>",
    "B1",
    "::std::clone::Clone",
    "::std::marker::Copy",
    "::std::marker::Send",
    "::std::convert::Into<{}>",
];

/// Traits with an associated type `Out`.
const WITH_OUT: [&str; 3] = ["O0", "O1", "P0<{}>"];

pub fn compare(seed: u64, modules: usize) -> Result<Counts, XtaskError> {
    let folder = std::path::absolute(format!("target/compare-shapes/{seed}"));
    let folder = folder.map_err(|e| failed("target/compare-shapes", e))?;
    let code = folder.join("src");
    std::fs::create_dir_all(&code).map_err(|e| failed(code.display(), e))?;
    let write =
        |path: &Path, text: &str| std::fs::write(path, text).map_err(|e| failed(path.display(), e));
    write(
        &folder.join("Cargo.toml"),
        "[package]\nname = \"shapes\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n",
    )?;
    let mut dice = Dice::new(seed);
    let drawn = (0..modules).map(|at| {
        let file = code.join(format!("m{at}.rs"));
        (file, Module(&mut dice).items())
    });
    let drawn = drawn.collect_vec();
    let parts = drawn.chunks(drawn.len().div_ceil(4));
    let parts = parts.map(<[_]>::to_vec).collect_vec();
    let kept = std::thread::scope(|scope| {
        let compile = |part: Vec<(PathBuf, Vec<String>)>| {
            let compiled = part.into_iter().map(|(file, items)| {
                let is_kept = compile(&file, items)?;
                Ok(is_kept.then_some(file))
            });
            compiled.collect::<Result<Vec<_>, XtaskError>>()
        };
        let parts = parts.into_iter();
        let threads = parts.map(|part| scope.spawn(move || compile(part)));
        let threads = threads.collect_vec().into_iter();
        let kept = threads.map(|thread| thread.join().expect("no panic"));
        kept.flatten_ok().collect::<Result<Vec<_>, XtaskError>>()
    })?;
    let files = kept.into_iter().flatten().collect_vec();
    println!("shapes {seed}\t{} of {modules} modules", files.len());
    let library = files.iter().map(|file| {
        let name = file.file_stem().unwrap_or_default();
        format!("pub mod {};\n", name.display())
    });
    write(&code.join("lib.rs"), &library.collect::<String>())?;

    let mut questions = BTreeSet::new();
    for file in &files {
        let text = std::fs::read_to_string(file).map_err(|e| failed(file.display(), e))?;
        // Items that rustc refused are missing.
        let has_all = |text_of: &str| {
            let words = text_of.split(|char: char| !char.is_alphanumeric());
            let mut names = words.filter(|word| NAMES.contains(word));
            names.all(|name| {
                let declared = [format!("struct {name}"), format!("trait {name}")];
                declared.iter().any(|item| text.contains(item))
            })
        };
        let mut module = Module(&mut dice);
        for _ in 0..EACH / 6 {
            let around = module.around();
            for _ in 0..6 {
                let asked = module.question(file, &around);
                let Question { ty, of_trait, .. } = &asked;
                let (params, lines) = (&around.params, &around.predicates);
                if has_all(&format!("{ty} {of_trait} {params} {lines}")) {
                    questions.insert(asked);
                }
            }
        }
    }
    let questions = questions.into_iter().collect_vec();
    SECONDS.store(30, Ordering::Relaxed);
    asked::compare(&format!("shapes-{seed}"), &folder, &questions)
}

/// Writes the items that rustc takes into `file`. Whether it comes to an end.
fn compile(file: &Path, mut items: Vec<String>) -> Result<bool, XtaskError> {
    for _ in 0..60 {
        let text = items.join("\n") + "\n";
        std::fs::write(file, text).map_err(|e| failed(file.display(), e))?;
        let output = Command::new("sh")
            .args([
                "-c",
                "ulimit -v 2000000; exec timeout 10 rustc \"$@\"",
                "sh",
            ])
            .args(["--edition=2024", "--crate-type=lib", "--emit=metadata"])
            .args(["--cap-lints=allow", "--error-format=short", "-o"])
            .args([&file.with_extension("rmeta"), file])
            .output()
            .map_err(|e| failed("rustc", e))?;
        if output.status.success() {
            return Ok(true);
        }
        let errors = String::from_utf8_lossy(&output.stderr);
        // `src/m7.rs:12:1: error[E0119]: ..`
        let start = format!("{}:", file.display());
        let lines = errors.lines().filter(|line| line.contains(": error"));
        let lines = lines.filter_map(|line| line.strip_prefix(&start)?.split(':').next());
        let lines: BTreeSet<usize> = lines.filter_map(|line| line.parse().ok()).collect();
        if lines.is_empty() {
            return Ok(false);
        }
        for line in lines {
            let item = &mut items[line - 1];
            // First without its derives: much depends on a type.
            *item = match item.starts_with("#[derive") {
                true => item.split_once(' ').expect("an item").1.to_string(),
                false => String::new(),
            };
        }
    }
    Ok(false)
}

/// `where` with these lines, and with `T: O0` for each `<T as O0>::Out` in them.
fn where_with(mut lines: Vec<String>) -> String {
    for name in ["T", "U"] {
        let bound = format!("{name}: O0");
        let is_used = lines
            .iter()
            .any(|line| line.contains(&format!("<{name} as O0>")));
        if is_used && !lines.contains(&bound) {
            lines.push(bound);
        }
    }
    match lines.is_empty() {
        true => String::new(),
        false => format!(" where {}", lines.join(", ")),
    }
}

struct Module<'d>(&'d mut Dice);

impl Module<'_> {
    /// A type with these parameters in it.
    fn ty(&mut self, params: &[&str], depth: usize) -> String {
        let is_param = !params.is_empty() && self.0.one_in(2);
        if is_param {
            return self.0.pick(params).to_string();
        }
        if depth == 0 || self.0.one_in(3) {
            return self.0.pick(&["S0", "S1", "S2", "u8", "String"]).to_string();
        }
        let forms = [
            "&'static {}",
            "::std::vec::Vec<{}>",
            "G0<{}>",
            "G0<{}>",
            "G1<{}, {}>",
            "G2<{}>",
            "({}, {})",
            "[{}; 2]",
            "::std::option::Option<{}>",
            "::std::boxed::Box<{}>",
            "N0<{}, 1>",
            "fn({}) -> {}",
            "*const {}",
            "<{} as O0>::Out",
        ];
        let form = *self.0.pick(&forms);
        self.fill(form, params, depth - 1)
    }

    /// `form` with a type for each `{}`.
    fn fill(&mut self, form: &str, params: &[&str], depth: usize) -> String {
        let mut parts = form.split("{}");
        let mut text = parts.next().unwrap_or_default().to_string();
        for part in parts {
            text += &self.ty(params, depth);
            text += part;
        }
        text
    }

    /// A trait without `Out`, or one with, or one that says what `Out` is.
    fn bound(&mut self, params: &[&str]) -> String {
        match self.0.below(8) {
            0..5 => {
                let form = *self.0.pick(&TRAITS);
                self.fill(form, params, 1)
            }
            5 | 6 => self.with_out(params),
            _ => {
                let of = self.with_out(params);
                let ty = self.ty(params, 1);
                match of.strip_suffix('>') {
                    Some(of) => format!("{of}, Out = {ty}>"),
                    None => format!("{of}<Out = {ty}>"),
                }
            }
        }
    }

    fn with_out(&mut self, params: &[&str]) -> String {
        let form = *self.0.pick(&WITH_OUT);
        self.fill(form, params, 1)
    }

    fn bounds(&mut self, params: &[&str]) -> String {
        let bounds = (0..self.0.below(3)).map(|_| self.bound(params));
        bounds.collect_vec().join(" + ")
    }

    /// `where` lines about types with these parameters.
    fn predicates(&mut self, params: &[&str], most: usize) -> Vec<String> {
        let mut lines = Vec::new();
        for _ in 0..self.0.below(most + 1) {
            let subject = match self.0.below(4) {
                0 => {
                    let param = self.0.pick(params);
                    format!("<{param} as O0>::Out")
                }
                1 => self.0.pick(params).to_string(),
                _ => self.ty(params, 1),
            };
            lines.push(format!("{subject}: {}", self.bound(params)));
        }
        lines
    }

    /// One item on each line.
    fn items(&mut self) -> Vec<String> {
        let mut items = Vec::new();
        let mut add = |item: String| items.push(item);
        for name in ["S0", "S1", "S2"] {
            let derives = *self.0.pick(&DERIVES);
            let field = *self.0.pick(&FIELDS);
            add(format!("{derives}pub struct {name}({field});"));
        }
        let derives = *self.0.pick(&DERIVES);
        add(format!("{derives}pub struct G0<T>(pub T);"));
        let field = *self.0.pick(&OPEN_FIELDS);
        add(format!(
            "pub struct G1<T, U = S0>(::std::marker::PhantomData<(T, U)>, {field});"
        ));
        add("pub struct G2<T: ?Sized>(pub ::std::boxed::Box<T>);".to_string());
        add("pub struct N0<T, const N: usize>(pub [T; N]);".to_string());
        for name in ["A0", "A1", "A2", "B0<X>", "B1<X = Self>"] {
            let above = match self.0.one_in(3) {
                true => format!(": {}", self.bound(&["Self"])),
                false => String::new(),
            };
            add(format!("pub trait {name}{above} {{}}"));
        }
        for name in ["O0", "O1", "P0<X>"] {
            let above = match self.0.one_in(4) {
                true => format!(": {}", self.bound(&["Self"])),
                false => String::new(),
            };
            let promise = match self.0.one_in(3) {
                true => format!(": {}", self.bound(&["Self"])),
                false => String::new(),
            };
            add(format!("pub trait {name}{above} {{ type Out{promise}; }}"));
        }
        for _ in 0..14 {
            let params: &[&str] = *self.0.pick(&[&[][..], &["T"], &["T"], &["T", "U"]]);
            let of_trait = match self.0.one_in(3) {
                true => self.with_out(params),
                false => {
                    let form = *self.0.pick(&TRAITS[..9]);
                    self.fill(form, params, 1)
                }
            };
            let own = match self.0.below(4) {
                0 if !params.is_empty() => params[0].to_string(),
                _ => self.ty(params, 2),
            };
            // Each parameter has to stand in the header.
            let header = format!("{of_trait} {own}");
            let mut words = header
                .split(|char: char| !char.is_alphanumeric())
                .collect_vec();
            words.retain(|word| params.contains(word));
            let has = |name: &&&str| words.contains(*name);
            let missing = params.iter().filter(|name| !has(name)).collect_vec();
            let own = match missing[..] {
                [] => own,
                [one] if params.len() == 1 => match self.0.one_in(2) {
                    true => format!("G0<{one}>"),
                    false => format!("::std::vec::Vec<{one}>"),
                },
                [one] => format!("({own}, {one})"),
                _ => "G1<T, U>".to_string(),
            };
            let (list, predicates) = match params.is_empty() {
                true => (String::new(), Vec::new()),
                false => {
                    let list = params.iter().map(|param| match self.bounds(params) {
                        none if none.is_empty() => param.to_string(),
                        bounds => format!("{param}: {bounds}"),
                    });
                    let list = list.collect_vec().join(", ");
                    (format!("<{list}>"), self.predicates(params, 2))
                }
            };
            let asks = where_with(predicates);
            let gives = match of_trait.starts_with('O') || of_trait.starts_with('P') {
                true => format!("type Out = {};", self.ty(params, 2)),
                false => String::new(),
            };
            items.push(format!(
                "impl{list} {of_trait} for {own}{asks} {{ {gives} }}"
            ));
        }
        for _ in 0..self.0.below(3) {
            let own = self.0.pick(&["S0", "S1", "G0<T>", "G1<T, U>"]).to_string();
            let list = match own.contains('T') {
                true => {
                    let bounds = self.bounds(&["T"]);
                    format!(
                        "<T: Sized + {bounds}{}>",
                        if own.contains('U') { ", U" } else { "" }
                    )
                }
                false => String::new(),
            };
            let list = list.replace("+ >", ">").replace("+ , ", ", ");
            let name = *self.0.pick(&["Send", "Sync"]);
            items.push(format!("unsafe impl{list} {name} for {own} {{}}"));
        }
        items
    }

    fn around(&mut self) -> Around {
        if self.0.one_in(4) {
            return Around {
                args: "()".to_string(),
                ..Around::default()
            };
        }
        let params: &[&str] = *self.0.pick(&[&["T"][..], &["T", "U"]]);
        let list = params.iter().map(|param| match self.bounds(params) {
            none if none.is_empty() => param.to_string(),
            bounds => format!("{param}: {bounds}"),
        });
        let list = list.collect_vec().join(", ");
        let predicates = self.predicates(params, 2);
        let args = params.iter();
        let args = args.map(|param| format!("core::marker::PhantomData<{param}>,"));
        Around {
            params: format!("<{list}>"),
            args: format!("({})", args.collect::<String>()),
            predicates: where_with(predicates).trim().to_string(),
        }
    }

    fn question(&mut self, file: &Path, around: &Around) -> Question {
        let params = match (around.params.is_empty(), around.params.contains("U")) {
            (true, _) => &[][..],
            (false, true) => &["T", "U"],
            (false, false) => &["T"],
        };
        let is_value = self.0.one_in(3);
        let ty = match self.0.one_in(12) {
            true => format!("dyn {}", self.bound(params)),
            false => self.ty(params, 2),
        };
        let (of_trait, kind) = match is_value {
            true => (self.with_out(params), Kind::Value("Out".to_string())),
            false => (self.bound(params), Kind::Has),
        };
        Question {
            place: (file.to_path_buf(), None),
            around: around.clone(),
            ty,
            of_trait,
            kind,
        }
    }
}
