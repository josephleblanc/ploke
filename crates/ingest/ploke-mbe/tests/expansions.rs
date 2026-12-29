//! The files in `rustc/` and what rustc makes of them, which `rustc/make.sh` has saved.
//!
//! Each file is read once as a whole, so every token knows its line in it. Macros are looked up by name in the order
//! of the file, as rustc does for these. An output is compared token by token with the one that rustc shows. Where
//! invisible groups are, the macro `trees!` shows in the files.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use ploke_mbe::{
    CrateName, DeclarativeMacro, Depth, Edition, ExpandError, ExpandFault, Expansion, Miss, Origin,
    OutputFault, Piece, Rule, RuleError, RuleFault, Token, TokenKind,
};

/// A macro call, or a definition whose name is behind the `!`.
struct Call<'t> {
    name: &'t Token,
    defines: Option<&'t Token>,
    inside: &'t [Token],
}

fn ident(token: &Token) -> Option<&str> {
    match token.kind()? {
        TokenKind::Ident(text) => Some(text),
        _ => None,
    }
}

fn is_punct(token: Option<&Token>, wanted: char) -> bool {
    matches!(token.and_then(Token::kind), Some(TokenKind::Punct(char, _)) if *char == wanted)
}

fn group_len(tokens: &[Token]) -> Option<usize> {
    let mut depth = 0;
    let end = tokens.iter().position(|token| {
        match token.kind() {
            Some(TokenKind::Open(_)) => depth += 1,
            Some(TokenKind::Close(_)) => depth -= 1,
            _ => {}
        }
        depth == 0
    });
    end.filter(|end| *end > 0).map(|end| end + 1)
}

/// All `name! ..` that are not inside a group.
fn calls(tokens: &[Token]) -> Vec<Call<'_>> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        let name = &tokens[at];
        if ident(name).is_some() && is_punct(tokens.get(at + 1), '!') {
            let defines = tokens.get(at + 2).filter(|token| ident(token).is_some());
            let open = at + 2 + usize::from(defines.is_some());
            if let Some(len) = group_len(&tokens[open..]) {
                let inside = &tokens[open + 1..open + len - 1];
                found.push(Call {
                    name,
                    defines,
                    inside,
                });
                at = open + len;
                continue;
            }
        }
        at += group_len(&tokens[at..]).unwrap_or(1);
    }
    found
}

struct File {
    text: String,
    piece: Piece,
}

/// Line and column, from 1.
type Place = (usize, usize);

impl File {
    fn read(name: &str) -> Self {
        let text = read(&format!("{name}.rs"));
        let piece = Piece::lex_file(&text).expect("tokens");
        Self { text, piece }
    }

    fn place(&self, origin: Origin) -> Place {
        let start = self.piece.bytes(origin).expect("in this file").start;
        let line_start = self.text[..start].rfind('\n').map_or(0, |at| at + 1);
        let line = self.text[..start].matches('\n').count() + 1;
        (line, self.text[line_start..start].chars().count() + 1)
    }

    fn token_place(&self, token: &Token) -> Place {
        self.place(token.origin().expect("a written token"))
    }
}

fn read(name: &str) -> String {
    let path = format!("{}/tests/rustc/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

struct Macros {
    edition: Edition,
    known: HashMap<String, DeclarativeMacro>,
}

impl Macros {
    fn new(edition: Edition) -> Self {
        let known = HashMap::new();
        Self { edition, known }
    }

    fn define(&mut self, name: &Token, rules: &[Token]) -> Result<(), String> {
        let name = ident(name).expect("a name");
        let read = DeclarativeMacro::read(name, rules, self.edition, &CrateName::home());
        let read = read.map_err(|error| error.to_string())?;
        self.known.insert(name.to_owned(), read);
        Ok(())
    }

    /// Expands a call and all calls in what comes out. Adds the text of each before and after.
    fn expand(
        &mut self,
        call: &Call,
        depth: Depth,
        steps: &mut Vec<[Vec<String>; 2]>,
    ) -> Result<(), ExpandError> {
        let name = ident(call.name).expect("a name");
        let Some(called) = self.known.get(name) else {
            return Ok(());
        };
        let expansion = called.expand(call.inside, depth)?;
        let mut before = vec![name.to_owned(), "!".to_owned(), "{".to_owned()];
        before.extend(texts(call.inside));
        before.push("}".to_owned());
        steps.push([before, texts(expansion.tokens())]);
        self.expand_all(&expansion, steps)
    }

    fn expand_all(
        &mut self,
        expansion: &Expansion,
        steps: &mut Vec<[Vec<String>; 2]>,
    ) -> Result<(), ExpandError> {
        for call in calls(expansion.tokens()) {
            match call.defines {
                Some(name) => self.define(name, call.inside).expect("rules"),
                None => self.expand(&call, expansion.depth(), steps)?,
            }
        }
        Ok(())
    }
}

/// The text of each visible token.
///
/// rustc prints `$crate` as `crate` where a macro has read it as `$x:ident`. Doc comments are raw strings for it.
fn texts(tokens: &[Token]) -> Vec<String> {
    let mut texts: Vec<String> = Vec::new();
    for kind in tokens.iter().filter_map(Token::kind) {
        match kind {
            TokenKind::Crate(_) => texts.push("crate".to_owned()),
            TokenKind::DocText(text) => texts.push(format!("r{text}")),
            TokenKind::Ident(text) if **text == *"crate" => {
                texts.pop_if(|last| last == "$");
                texts.push("crate".to_owned());
            }
            other => texts.push(other.to_string()),
        }
    }
    texts
}

/// For each line with a call: what `-Ztrace-macros` shows, as pairs of before and after.
fn trace(name: &str) -> BTreeMap<usize, Vec<[Vec<String>; 2]>> {
    let mut found: BTreeMap<usize, Vec<[Vec<String>; 2]>> = BTreeMap::new();
    let text = read(&format!("{name}.txt"));
    assert!(!text.contains("\nerror"), "rustc accepts {name}.rs");
    for note in text.split("note: trace_macro\n").skip(1) {
        let mut parts = note.split(" = note: ");
        let place = parts.next().expect("the place");
        let line = place.rsplit(':').nth(1).and_then(|line| line.parse().ok());
        let shown = |part: &str| {
            let part = part.trim_end();
            let (_, code) = part.split_once('`').expect("a quoted text");
            let code = code.strip_suffix('`').expect("a quoted text");
            texts(Piece::lex(code, 0).expect("tokens").tokens())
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
    let file = File::read(name);
    let mut wanted = trace(name);
    let mut macros = Macros::new(edition);
    let mut wrong = Vec::new();
    for call in calls(file.piece.tokens()) {
        if let Some(defined) = call.defines {
            macros.define(defined, call.inside).expect("rules");
            continue;
        }
        let (line, _) = file.token_place(call.name);
        let mut steps = Vec::new();
        let done = macros.expand(&call, Depth::default(), &mut steps);
        let wanted = wanted
            .remove(&line)
            .unwrap_or_else(|| panic!("rustc shows no call in line {line}"));
        if done.is_err() || steps != wanted {
            wrong.push(format!(
                "{name}.rs:{line} {done:?}\n ours {steps:?}\nrustc {wanted:?}"
            ));
        }
    }
    assert!(wanted.is_empty(), "rustc shows more calls: {wanted:?}");
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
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

/// The same kinds of error for rustc and for this crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fault {
    /// With the first token that no rule matches, or `None` at the end of the call.
    NoMatch(Option<Place>),
    Ambiguous(Option<Place>),
    /// `syn` and rustc find different places, so only the line counts.
    Fragment,
    Output(Output),
    MayNotFollow,
    Rule,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Output {
    StillRepeats,
    NoRepeat,
    Empty,
    Lengths,
    NoVariable,
    Depth,
    CountInside,
    ConcatPart,
    ConcatName,
}

/// For each line the errors of rustc, and all places in it.
fn errors_of_rustc(name: &str) -> BTreeMap<usize, (BTreeSet<Fault>, Vec<usize>)> {
    let text = read(&format!("{name}.txt"));
    let mut found: BTreeMap<usize, (BTreeSet<Fault>, Vec<usize>)> = BTreeMap::new();
    let start = format!("{name}.rs:");
    for line in text.lines().filter_map(|line| line.strip_prefix(&start)) {
        let Some((place, message)) = line.split_once(": error: ") else {
            assert!(line.contains(": note: "), "{line}");
            continue;
        };
        let (line, column) = place.split_once(':').expect("a line and a column");
        let place: Place = (line.parse().expect("line"), column.parse().expect("column"));
        let has = |part: &str| message.contains(part);
        // In the order of rustc's steps: a rule is read, then matched, then its output is made.
        let fault = if has("which is not allowed for") {
            Fault::MayNotFollow
        } else if has("no rules expected") {
            Fault::NoMatch(Some(place))
        } else if has("unexpected end of macro invocation") {
            Fault::NoMatch(None)
        } else if has("local ambiguity") {
            Fault::Ambiguous(Some(place))
        } else if has("still repeating") {
            Fault::Output(Output::StillRepeats)
        } else if has("no syntax variables") {
            Fault::Output(Output::NoRepeat)
        } else if has("must repeat at least once") {
            Fault::Output(Output::Empty)
        } else if has("repeats 2 times, but") {
            Fault::Output(Output::Lengths)
        } else if has("is not recognized in meta-variable expression") {
            Fault::Output(Output::NoVariable)
        } else if has("depth parameter") {
            Fault::Output(Output::Depth)
        } else if has("can not be placed inside") {
            Fault::Output(Output::CountInside)
        } else if has("must be of type `ident`") || has("does not support raw") {
            Fault::Output(Output::ConcatPart)
        } else if has("not generating a valid identifier") {
            Fault::Output(Output::ConcatName)
        } else if RULE_ERRORS.iter().any(|part| has(part)) {
            Fault::Rule
        } else {
            Fault::Fragment
        };
        let entry = found.entry(place.0).or_default();
        entry.0.insert(fault);
        entry.1.push(place.1);
    }
    found
}

const RULE_ERRORS: &[&str] = &[
    "missing fragment specifier",
    "invalid fragment specifier",
    "duplicate matcher binding",
    "repetition matches empty",
    "does not take a separator",
    "expected one of: `*`",
    "expected `=>`, found",
    "expected `;`, found",
    "macro rhs must be delimited",
    "must contain at least one rule",
    "expected identifier or string literal",
    "must have at least two elements",
    "must be referenced using a dollar sign",
    "unrecognized metavariable expression",
    "unexpected token: $",
];

fn fault_of(file: &File, error: &ExpandFault) -> Option<Fault> {
    let place = |at: &Option<Token>| at.as_ref().map(|token| file.token_place(token));
    Some(match error {
        ExpandFault::NoMatch { misses } => {
            let furthest = misses.iter().map(|miss| miss.matched).max();
            let is_furthest = |miss: &&Miss| Some(miss.matched) == furthest;
            let miss = misses.iter().find(is_furthest).expect("a rule was tried");
            Fault::NoMatch(place(&miss.at))
        }
        ExpandFault::Ambiguous { at, .. } => Fault::Ambiguous(place(at)),
        ExpandFault::Fragment { .. } => Fault::Fragment,
        ExpandFault::Output { fault, .. } => Fault::Output(match fault {
            OutputFault::StillRepeats { .. } => Output::StillRepeats,
            OutputFault::NoRepeat => Output::NoRepeat,
            OutputFault::Empty => Output::Empty,
            OutputFault::Lengths { .. } => Output::Lengths,
            OutputFault::NoVariable { .. } => Output::NoVariable,
            OutputFault::Depth { .. } => Output::Depth,
            OutputFault::CountInside { .. } => Output::CountInside,
            OutputFault::ConcatPart { .. } => Output::ConcatPart,
            OutputFault::ConcatName { .. } => Output::ConcatName,
        }),
        // rustc says nothing more about calls of a macro that it could not read.
        ExpandFault::Unreadable { .. } => return None,
        ExpandFault::TooDeep { .. } | ExpandFault::Unbalanced { .. } | ExpandFault::Tokens(_) => {
            panic!("not in these files: {error}")
        }
    })
}

fn compare_with_errors(name: &str) {
    let file = File::read(name);
    let wanted = errors_of_rustc(name);
    let mut found: BTreeMap<usize, BTreeSet<Fault>> = BTreeMap::new();
    let mut macros = Macros::new(Edition::E2024);
    for call in calls(file.piece.tokens()) {
        let (line, _) = file.token_place(call.name);
        if let Some(defined) = call.defines {
            if macros.define(defined, call.inside).is_err() {
                found.entry(line).or_default().insert(Fault::Rule);
                continue;
            }
            for rule in &macros.known[ident(defined).expect("a name")].rules {
                let Rule::Unreadable(RuleError { at, fault }) = rule else {
                    continue;
                };
                let (line, column) = file.token_place(at);
                let fault = match fault {
                    RuleFault::MayNotFollow { .. } => {
                        let columns = &wanted.get(&line).expect("rustc refuses it").1;
                        assert!(columns.contains(&column), "{name}.rs:{line}:{column}");
                        Fault::MayNotFollow
                    }
                    _ => Fault::Rule,
                };
                found.entry(line).or_default().insert(fault);
            }
            continue;
        }
        let Err(error) = macros.expand(&call, Depth::default(), &mut Vec::new()) else {
            continue;
        };
        // rustc reports what goes wrong with an output at the rule.
        let line = match &*error.fault {
            ExpandFault::Output { at, .. } => file.place(*at).0,
            _ => line,
        };
        if let Some(fault) = fault_of(&file, &error.fault) {
            found.entry(line).or_default().insert(fault);
        }
    }
    let wanted: BTreeMap<_, _> = wanted
        .into_iter()
        .map(|(line, (faults, _))| (line, faults))
        .collect();
    let lines: BTreeSet<_> = wanted.keys().chain(found.keys()).collect();
    let wrong: Vec<_> = lines
        .into_iter()
        .filter(|line| wanted.get(line) != found.get(line))
        .map(|line| {
            let (ours, theirs) = (found.get(line), wanted.get(line));
            format!("{name}.rs:{line}: ours {ours:?}, rustc {theirs:?}")
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn what_rustc_refuses_is_refused_at_the_same_place() {
    compare_with_errors("rejected");
}

#[test]
fn expressions_that_rustc_refuses_are_refused() {
    compare_with_errors("rejected_unstable");
}

#[test]
fn the_limit_on_depth_is_that_of_rustc() {
    let file = File::read("depth");
    let mut macros = Macros::new(Edition::E2024);
    let mut results = Vec::new();
    for call in calls(file.piece.tokens()) {
        match call.defines {
            Some(name) => macros.define(name, call.inside).expect("rules"),
            None => results.push(macros.expand(&call, Depth::default(), &mut Vec::new())),
        }
    }
    // rustc has one error for this file, about the second call.
    assert_eq!(
        read("depth.txt").matches("recursion limit reached").count(),
        1
    );
    let faults: Vec<_> = results
        .into_iter()
        .map(|result| result.err().map(|error| *error.fault))
        .collect();
    assert_eq!(faults, [None, Some(ExpandFault::TooDeep { limit: 128 })]);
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
    "starts! { gen } ty: first, rustc second",
    "starts! { impl } ty: error, rustc first",
    "starts! { try } path: first, rustc error",
    "starts! { unsafe } meta: first, rustc error",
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

/// Compares for each token and kind of fragment whether the fragment can start there, and whether it then parses.
#[test]
fn fragments_start_where_rustc_starts_them() {
    let file = File::read("starts");
    let mut macros = Macros::new(Edition::E2024);
    let mut ours: BTreeMap<String, &str> = BTreeMap::new();
    for call in calls(file.piece.tokens()) {
        if let Some(name) = call.defines {
            macros.define(name, call.inside).expect("rules");
            continue;
        }
        let (line, _) = file.token_place(call.name);
        let first = macros.known[ident(call.name).expect("a name")]
            .expand(call.inside, Depth::default())
            .expect("the outer macros take all of these");
        let mut inner = vec![first];
        while let Some(expansion) = inner.pop() {
            for call in calls(expansion.tokens()) {
                let name = ident(call.name).expect("a name");
                let done = macros.known[name].expand(call.inside, expansion.depth());
                let Some(kind) = name.strip_prefix("as_") else {
                    inner.push(done.expect("`starts!` takes all tokens"));
                    continue;
                };
                let result = match done.map(|done| done.rule()).map_err(|error| *error.fault) {
                    Ok(0) => "first",
                    Ok(_) => "second",
                    Err(ExpandFault::Fragment { rule: 0, .. }) => "error",
                    Err(other) => panic!("line {line}: {other}"),
                };
                ours.insert(format!("{line} {kind}"), result);
            }
        }
    }
    let table = read("starts.txt");
    let mut wrong = Vec::new();
    let mut count = 0;
    for row in table.lines().skip(2) {
        let (line, results) = row.split_once(":").expect("a line and its results");
        for result in results.split_whitespace() {
            let (kind, theirs) = result.split_once("=").expect("a kind and a result");
            let ours = ours[&format!("{line} {kind}")];
            count += 1;
            // For a keyword in place of a pattern rustc reports an error too, but goes on after it.
            let goes_on = kind == "pat" && row.contains(" pat_param=error");
            let theirs = if goes_on { "error" } else { theirs };
            if ours != theirs {
                let source = file
                    .text
                    .lines()
                    .nth(line.parse::<usize>().expect("line") - 1);
                wrong.push(format!(
                    "{} {kind}: {ours}, rustc {theirs}",
                    source.expect("line")
                ));
            }
        }
    }
    assert_eq!(count, ours.len());
    assert_eq!(wrong, DIFFERENT);
}

/// Twice the length must take about twice the time.
#[test]
#[ignore = "prints times; run it in a release build"]
fn cost() {
    let rules = [
        ("($($t:tt)*) => { $($t)* }", "a (b) =>"),
        ("($($e:expr),* $(,)?) => { $($e;)* }", "a + f(b),"),
        (
            "($($i:item)*) => { $($i)* }",
            "pub fn a(b: u8) -> u8 { b + 1 }",
        ),
        (
            "($($v:vis $n:ident: $t:ty;)*) => { $($v $n $t)* }",
            "pub a: Vec<u8>;",
        ),
        ("({ $($s:stmt;)* }) => { $($s)* }", "let a = b;"),
        ("($($($t:tt)|+),* $(,)?) => { $($($t)*)* }", "a | b | c,"),
        ("($($a:ident)* $(; $($b:ident)*)?) => { $($a)* }", "a"),
    ];
    for (rules, part) in rules {
        let mut macros = Macros::new(Edition::E2021);
        let rules = Piece::lex(rules, 0).expect("tokens");
        let name = Piece::lex("m", 0).expect("a name");
        macros
            .define(&name.tokens()[0], rules.tokens())
            .expect("rules");
        let times = [5_000, 10_000, 20_000, 40_000].map(|count| {
            let mut text = format!("{part}\n").repeat(count);
            if part.starts_with("let") {
                text = format!("{{ {text} }}");
            }
            let call = Piece::lex(&text, 0).expect("tokens");
            let start = std::time::Instant::now();
            let done = macros.known["m"].expand(call.tokens(), Depth::default());
            assert!(!done.expect("an expansion").tokens().is_empty());
            start.elapsed()
        });
        println!("{part:40} {times:?}");
    }
}
