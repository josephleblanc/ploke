//! The files in `rustc/` and what rustc makes of them, which `rustc/make.sh` has saved.
//!
//! Macros are looked up by name in the order of the file, as rustc does for these. An output is compared token by
//! token with the one that rustc shows. Where invisible groups are, the macro `trees!` shows in the files.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use ploke_mbe::{Bracket, Edition, ExpandError, PackageIndex, Rules, TokenKind, Tokens, Toolchain};

fn read(name: &str) -> String {
    let path = format!("{}/tests/rustc/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn lex(text: &str) -> Tokens {
    Tokens::lex(text, 0..text.len()).expect("tokens")
}

/// A macro call, or a definition whose name is behind the `!`. The numbers are those of tokens.
struct Call {
    name: usize,
    defines: Option<usize>,
    inside: Tokens,
}

/// The place behind the bracket that closes the one at `open`.
fn end_of_group(tokens: &Tokens, open: usize) -> usize {
    let mut depth = 0;
    for at in open..tokens.len() {
        match tokens.get(at).expect("in the range").kind {
            TokenKind::Open(_) => depth += 1,
            TokenKind::Close(_) => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return at + 1;
        }
    }
    panic!("a bracket is open");
}

/// All `name! ..` that are not inside a group.
fn calls(tokens: &Tokens) -> Vec<Call> {
    let kind = |at: usize| tokens.get(at).map(|token| token.kind);
    let is_name = |at: usize| kind(at) == Some(TokenKind::Ident);
    let mut found = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        let is_open = matches!(kind(at), Some(TokenKind::Open(_)));
        let end = if is_open {
            end_of_group(tokens, at)
        } else {
            at + 1
        };
        if !is_name(at) || at + 2 >= tokens.len() || tokens.text_of(at + 1) != "!" {
            at = end;
            continue;
        }
        let defines = Some(at + 2).filter(|at| is_name(*at));
        let open = at + 2 + usize::from(defines.is_some());
        let end = end_of_group(tokens, open);
        let inside = match end - open {
            2 => Tokens::default(),
            _ => tokens.part(tokens.bytes(open + 1..end - 1)),
        };
        found.push(Call {
            name: at,
            defines,
            inside,
        });
        at = end;
    }
    found
}

/// The text of each visible token. rustc prints `$crate` as `crate` where a macro has read it as `$x:ident`.
fn texts(tokens: &Tokens) -> Vec<String> {
    let mut texts: Vec<String> = Vec::new();
    for at in 0..tokens.len() {
        let text = match tokens.get(at).expect("in the range").kind {
            TokenKind::Open(Bracket::Fragment { .. })
            | TokenKind::Close(Bracket::Fragment { .. }) => continue,
            TokenKind::Crate(_) | TokenKind::Own(_) => "crate",
            _ => tokens.text_of(at).trim(),
        };
        if text == "crate" {
            texts.pop_if(|last| last == "$");
        }
        texts.push(text.to_owned());
    }
    texts
}

/// The line of the file, from 1.
fn line_of(tokens: &Tokens, text: &str, at: usize) -> usize {
    let origin = tokens.get(at).expect("in the range").origin;
    text[..origin.written().expect("in the file")]
        .matches('\n')
        .count()
        + 1
}

/// What a call gets and what it makes.
type Step = [Vec<String>; 2];

struct Macros {
    edition: Edition,
    known: HashMap<String, Rules>,
}

impl Macros {
    fn define(&mut self, tokens: &Tokens, name: usize, rules: &Tokens) -> Result<(), String> {
        let name = tokens.text_of(name).to_owned();
        let read = Rules::for_toolchain(rules.clone(), self.edition, Toolchain::Nightly);
        let read = read.map_err(|error| format!("{name}: {error}"))?;
        self.known.insert(name, read);
        Ok(())
    }

    /// Expands a call and all calls in what comes out.
    fn expand(&mut self, name: &str, call: &Tokens, steps: &mut Vec<Step>) -> Result<(), String> {
        let Some(called) = self.known.get(name) else {
            return Ok(());
        };
        let made = called.expand(call, PackageIndex(0));
        let made = made.map_err(|error| format!("{name}: {error}"))?;
        let mut before = vec![name.to_owned(), "!".to_owned(), "{".to_owned()];
        before.extend(texts(call));
        before.push("}".to_owned());
        steps.push([before, texts(&made)]);
        for call in calls(&made) {
            match call.defines {
                Some(name) => self.define(&made, name, &call.inside)?,
                None => self.expand(made.text_of(call.name), &call.inside, steps)?,
            }
        }
        Ok(())
    }
}

/// For each line with a call: what `-Ztrace-macros` shows, as pairs of before and after.
fn trace(name: &str) -> BTreeMap<usize, Vec<Step>> {
    let mut found: BTreeMap<usize, Vec<Step>> = BTreeMap::new();
    let text = read(&format!("{name}.txt"));
    assert!(!text.contains("\nerror"), "rustc accepts {name}.rs");
    for note in text.split("note: trace_macro\n").skip(1) {
        let mut parts = note.split(" = note: ");
        let place = parts.next().expect("the place");
        let line = place.rsplit(':').nth(1).and_then(|line| line.parse().ok());
        let shown = |part: &str| {
            let (_, code) = part.trim_end().split_once('`').expect("a quoted text");
            texts(&lex(code.strip_suffix('`').expect("a quoted text")))
        };
        let parts: Vec<_> = parts.map(shown).collect();
        let (steps, rest) = parts.as_chunks::<2>();
        assert!(rest.is_empty(), "each `expanding` has a `to`");
        let known = found.entry(line.expect("a line")).or_default();
        known.extend_from_slice(steps);
    }
    found
}

fn compare_with_trace(name: &str, edition: Edition) {
    let text = read(&format!("{name}.rs"));
    let tokens = lex(&text);
    let mut wanted = trace(name);
    let known = HashMap::new();
    let mut macros = Macros { edition, known };
    let mut wrong = Vec::new();
    for call in calls(&tokens) {
        let line = line_of(&tokens, &text, call.name);
        if let Some(defined) = call.defines {
            if let Err(error) = macros.define(&tokens, defined, &call.inside) {
                wrong.push(format!("{name}.rs:{line} {error}"));
            }
            continue;
        }
        let mut steps = Vec::new();
        let called = tokens.text_of(call.name);
        let done = macros.expand(called, &call.inside, &mut steps);
        let wanted = wanted
            .remove(&line)
            .unwrap_or_else(|| panic!("rustc shows no call in line {line}"));
        if done.is_err() || steps != wanted {
            let different = steps
                .iter()
                .zip(&wanted)
                .find(|(ours, theirs)| ours != theirs);
            let show = |step: &Step| format!("{} => {}", step[0].join(" "), step[1].join(" "));
            let shown = different
                .map(|(ours, theirs)| format!("\n ours {}\nrustc {}", show(ours), show(theirs)));
            let shown = shown.unwrap_or_default();
            let counts = (steps.len(), wanted.len());
            wrong.push(format!("{name}.rs:{line} {counts:?} {done:?}{shown}"));
        }
    }
    assert!(wanted.is_empty(), "rustc shows more calls: {wanted:?}");
    let count = wrong.len();
    assert!(wrong.is_empty(), "{count}\n{}", wrong.join("\n\n"));
}

#[test]
fn outputs_are_those_of_rustc() {
    compare_with_trace("accepted", Edition::E2024);
}

#[test]
fn kinds_go_by_the_edition_of_the_macro() {
    compare_with_trace("accepted_2018", Edition::E2018);
}

#[test]
fn outputs_with_expressions_are_those_of_rustc() {
    compare_with_trace("unstable", Edition::E2024);
}

/// Compares for each token and kind of fragment whether the fragment can start there, and whether it then parses.
#[test]
fn fragments_start_where_rustc_starts_them() {
    let text = read("starts.rs");
    let tokens = lex(&text);
    let edition = Edition::E2024;
    let known = HashMap::new();
    let mut macros = Macros { edition, known };
    let mut ours: BTreeMap<String, &str> = BTreeMap::new();
    for call in calls(&tokens) {
        if let Some(name) = call.defines {
            let read = macros.define(&tokens, name, &call.inside);
            read.expect("rules");
            continue;
        }
        let line = line_of(&tokens, &text, call.name);
        let first = macros.known[tokens.text_of(call.name)].expand(&call.inside, PackageIndex(0));
        let mut inner = vec![first.expect("the outer macros take all of these")];
        while let Some(made) = inner.pop() {
            for call in calls(&made) {
                let name = made.text_of(call.name);
                let done = macros.known[name].expand(&call.inside, PackageIndex(0));
                let Some(kind) = name.strip_prefix("as_") else {
                    inner.push(done.expect("`starts!` takes all tokens"));
                    continue;
                };
                let result = match done {
                    Ok(made) if made.is_empty() => "first",
                    Ok(_) => "second",
                    Err(ExpandError::Unparsable { .. }) => "error",
                    Err(other) => panic!("line {line}: {other}"),
                };
                ours.insert(format!("{line} {kind}"), result);
            }
        }
    }
    let mut wrong = Vec::new();
    let mut count = 0;
    for row in read("starts.txt").lines().skip(2) {
        let (line, results) = row.split_once(":").expect("a line and its results");
        for result in results.split_whitespace() {
            let (kind, theirs) = result.split_once("=").expect("a kind and a result");
            let ours = ours[&format!("{line} {kind}")];
            count += 1;
            // For a keyword in place of a pattern rustc reports an error too, but goes on after it.
            let goes_on = kind == "pat" && row.contains(" pat_param=error");
            let theirs = if goes_on { "error" } else { theirs };
            if ours != theirs {
                let number = line.parse::<usize>().expect("line") - 1;
                let source = text.lines().nth(number).expect("line");
                wrong.push(format!("{source} {kind}: {ours}, rustc {theirs}"));
            }
        }
    }
    assert_eq!(count, ours.len());
    assert_eq!(wrong, DIFFERENT, "{}", wrong.join("\n"));
}

/// rustc refuses all of these. Where it matches the first rule, it reports an error and goes on.
const DIFFERENT: &[&str] = &[
    "starts! { dyn } ty: error, rustc first",
    "starts! { fn } ty: error, rustc first",
    // A keyword since edition 2024, but the edition of a token is not known here.
    "starts! { gen } expr: first, rustc error",
    "starts! { gen } expr_2021: first, rustc error",
    "starts! { gen } meta: first, rustc error",
    "starts! { gen } pat: first, rustc error",
    "starts! { gen } pat_param: first, rustc error",
    "starts! { gen } path: first, rustc error",
    "starts! { gen } stmt: first, rustc error",
    "starts! { impl } ty: error, rustc first",
    "starts! { try } path: first, rustc error",
    "starts! { 'a } ty: error, rustc first",
    "starts! { ... } expr: error, rustc first",
    "starts! { ... } expr_2021: error, rustc first",
    "starts! { ... } pat: error, rustc first",
    "starts! { ... } pat_param: error, rustc first",
    "starts! { ... } stmt: error, rustc first",
    "starts! { ..= } expr: error, rustc first",
    "starts! { ..= } expr_2021: error, rustc first",
    "starts! { ..= } stmt: error, rustc first",
    // rustc knows that another macro has read this lifetime, and takes it for the label of a block.
    "give_lifetime! { 'a } block: second, rustc error",
    "give_lifetime! { 'a } ty: error, rustc first",
];

/// The lines of `{name}.rs` that are refused here but not by rustc, and the other way round. An error in what a rule
/// makes is in the line of the rule for rustc.
fn differences_in_errors(name: &str) -> Vec<String> {
    let text = read(&format!("{name}.rs"));
    let saved = read(&format!("{name}.txt"));
    let start = format!("{name}.rs:");
    let errors = saved.lines().filter(|line| line.contains(": error: "));
    let theirs = errors.filter_map(|line| {
        let number = line.strip_prefix(&start)?.split(':').next()?;
        Some(number.parse::<usize>().expect("a line"))
    });
    let theirs: BTreeSet<_> = theirs.collect();

    let tokens = lex(&text);
    let edition = Edition::E2024;
    let known = HashMap::new();
    let mut macros = Macros { edition, known };
    let mut defined = HashMap::new();
    let mut ours = BTreeSet::new();
    for call in calls(&tokens) {
        let line = line_of(&tokens, &text, call.name);
        if let Some(name) = call.defines {
            defined.insert(tokens.text_of(name).to_owned(), line);
            if macros.define(&tokens, name, &call.inside).is_err() {
                ours.insert(line);
            }
            continue;
        }
        let name = tokens.text_of(call.name);
        if macros.expand(name, &call.inside, &mut Vec::new()).is_err() {
            let is_in_call = theirs.contains(&line);
            ours.insert(if is_in_call { line } else { defined[name] });
        }
    }
    assert!(theirs.len() > 10, "{saved}");
    let lines: Vec<_> = text.lines().collect();
    let different = ours.symmetric_difference(&theirs);
    different.map(|line| lines[line - 1].to_owned()).collect()
}

#[test]
fn what_rustc_refuses_is_refused() {
    // The inside of a block is not read, since bodies are not in the graph.
    let known = ["commits! { block { a b } }"];
    assert_eq!(differences_in_errors("rejected"), known);
}

#[test]
fn expressions_that_rustc_refuses_are_refused() {
    let none: [&str; 0] = [];
    assert_eq!(differences_in_errors("rejected_unstable"), none);
}
