//! `--recorded`: whether what ploke reads in the place of a derive of a package, from the record of `cargo xtask record-macros`,
//! is what rustc has there. The measure is `-Zunpretty=expanded` of each library of the workspace, which the macros made without
//! a recorder.

use std::collections::BTreeMap;

use quote::ToTokens;
use syn::buffer::{Cursor, TokenBuffer};
use syn::visit::Visit;
use syn_parser::parser::nodes::{CallOutcome, DerivedBy};
use syn_parser::{GraphAccess, parse_crate_with_packages};

use super::failed;
use super::members::{Expanded, WRAPPER, check_workspace, expanded, members};
use crate::XtaskError;
use crate::std_record::known_packages;

/// Words of an item. Left out is what does not say what runs, or what rustc prints in its own way: attributes, and the commas
/// before a brace or any closing bracket and after a closing brace.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Word {
    Is(String),
    /// A call of a macro. rustc has what it makes in its place.
    Call,
}

fn words_of(item: &syn::Item, keeps_calls: bool) -> Vec<Word> {
    let tokens = TokenBuffer::new2(item.to_token_stream());
    let mut words = Vec::new();
    add_words(tokens.begin(), &mut words, keeps_calls);
    words
}

fn add_words(mut at: Cursor, words: &mut Vec<Word>, keeps_calls: bool) {
    let is = |word: Option<&Word>, text: &str| matches!(word, Some(Word::Is(it)) if it == text);
    fn skip(at: Cursor<'_>, sign: char) -> Cursor<'_> {
        match at.punct() {
            Some((found, next)) if found.as_char() == sign => next,
            _ => at,
        }
    }
    while !at.eof() {
        if let Some((inside, kind, _, next)) = at.any_group() {
            let (open, close) = match format!("{kind:?}").as_str() {
                "Parenthesis" => ("(", ")"),
                "Bracket" => ("[", "]"),
                "Brace" => ("{", "}"),
                _ => ("", ""),
            };
            if open == "{" && is(words.last(), ",") {
                words.pop();
            }
            words.push(Word::Is(open.to_string()));
            add_words(inside, words, keeps_calls);
            if is(words.last(), ",") {
                words.pop();
            }
            words.push(Word::Is(close.to_string()));
            at = match close {
                "}" => skip(next, ','),
                _ => next,
            };
            continue;
        }
        let (tree, next) = at.token_tree().expect("it is not at the end");
        let text = tree.to_string();
        let group = skip(next, '!').any_group();
        at = match (text.as_str(), group) {
            ("#", Some((.., next))) => next,
            ("!", Some((.., next))) if !keeps_calls && is_name(words.last()) => {
                while is_name(words.last()) || is(words.last(), ":") {
                    words.pop();
                }
                words.push(Word::Call);
                skip(next, ';')
            }
            _ => {
                if text == ">" && is(words.last(), ",") {
                    words.pop();
                }
                words.push(Word::Is(text.replace("r#", "")));
                next
            }
        };
    }
}

fn is_name(word: Option<&Word>) -> bool {
    const KEYWORDS: [&str; 7] = ["return", "in", "if", "match", "else", "while", "break"];
    let Some(Word::Is(word)) = word else {
        return false;
    };
    let mut letters = word.chars();
    letters
        .next()
        .is_some_and(|it| it.is_alphabetic() || it == '_')
        && !KEYWORDS.contains(&word.as_str())
}

/// How many words are the same from the start on.
fn same_words(one: &[Word], other: &[Word]) -> usize {
    one.iter().zip(other).take_while(|(a, b)| a == b).count()
}

/// Whether `rustc` is `ploke` with something in the place of each call.
fn fits(ploke: &[Word], rustc: &[Word]) -> bool {
    let mut parts = ploke.split(|word| *word == Word::Call);
    let first = parts.next().expect("there is always one part");
    let Some(mut rest) = rustc.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<_> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        let found = match part.is_empty() {
            true => Some(0),
            false => rest.windows(part.len()).position(|here| here == part),
        };
        let Some(at) = found else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    rest.ends_with(last)
}

/// An item that a derive made, as rustc prints it.
struct Made {
    words: Vec<Word>,
    /// The first impl in it.
    header: String,
    is_found: bool,
    /// Whether an impl in it says that a derive of a package made it.
    is_derived: bool,
}

/// All items of a library that a derive can have made.
#[derive(Default)]
struct AllMade(Vec<Made>);

impl AllMade {
    fn add(&mut self, item: &syn::Item) {
        #[derive(Default)]
        struct First(Option<String>, bool);
        impl Visit<'_> for First {
            fn visit_item_impl(&mut self, item: &syn::ItemImpl) {
                let header = header(item);
                let mut attributes = item.attrs.iter();
                // Those that no derive of `std` names are for the compiler alone.
                let for_compiler = ["StructuralPartialEq", "TrivialClone"];
                self.1 |= attributes.any(|it| it.path().is_ident("automatically_derived"))
                    && !super::derived::is_built_in(item)
                    && !for_compiler.iter().any(|name| header.starts_with(name));
                self.0.get_or_insert(header);
            }
        }
        let mut first = First::default();
        first.visit_item(item);
        self.0.push(Made {
            words: words_of(item, true),
            header: first.0.unwrap_or_else(|| "no impl".to_string()),
            is_found: false,
            is_derived: first.1,
        });
    }
}

impl Visit<'_> for AllMade {
    fn visit_item(&mut self, item: &syn::Item) {
        match item {
            syn::Item::Mod(_) | syn::Item::Fn(_) => syn::visit::visit_item(self, item),
            syn::Item::Const(one) if one.ident != "_" => syn::visit::visit_item(self, item),
            // What is in the block of it was made with it.
            syn::Item::Const(_) => self.add(item),
            item => {
                self.add(item);
                syn::visit::visit_item(self, item);
            }
        }
    }
}

fn header(item: &syn::ItemImpl) -> String {
    let of = item.trait_.as_ref().map(|(_, path, _)| path);
    let of = of.map(|path| path.segments.last().expect("a name").ident.to_string());
    let on = item.self_ty.to_token_stream();
    format!("{} for {on}", of.unwrap_or_else(|| "its own".to_string()))
}

pub(super) fn compare(only: &[&str]) -> Result<(), XtaskError> {
    // The library, and all other targets too: ploke reads each
    let script = WRAPPER.replace("    *\" --test \"*) exit 0;;\n", "    *\" --test \"*) ;;\n");
    let folder = check_workspace("recorded", &script, &["--all-targets"])?;
    let root = std::env::current_dir().map_err(|e| failed("this folder", e))?;
    let known = known_packages()?;
    let (mut wrong, mut lines) = (0, Vec::new());
    for (member, name) in members(&root)? {
        if !only.is_empty() && !only.contains(&&*name) {
            continue;
        }
        let rustc = expanded(&folder, &name)?;
        let features = known.features_of_builds([(&*member, &*name, "")]).remove(0);
        let features = features.ok_or_else(|| failed(&name, "not in the build"))?;
        let (library, others): (Vec<_>, Vec<_>) = rustc
            .iter()
            .partition(|one| !one.is_test && one.features == features.normal);
        let read = |units: &[&Expanded]| {
            let mut all = AllMade::default();
            for unit in units {
                match syn::parse_file(&unit.text) {
                    Ok(file) => all.visit_file(&file),
                    // rustc prints some code in a way that is none
                    Err(error) if unit.is_test => println!("{name}\ttests not read\t{error}"),
                    Err(error) => return Err(failed(&name, error)),
                }
            }
            Ok::<_, XtaskError>(all)
        };
        let mut all = read(&library)?;
        let others = read(&others)?;

        let parsed = parse_crate_with_packages(&member, known);
        let mut parsed = parsed.map_err(|e| failed(&name, e))?;
        let graph = parsed.extract_merged_graph();
        let graph = graph.ok_or_else(|| failed(&name, "no graph"))?;
        let recorded = graph.impls().iter();
        let recorded = recorded.filter(|it| it.derived_by == Some(DerivedBy::Recorded));
        let recorded: std::collections::HashSet<_> =
            recorded.filter_map(|it| it.span.call()).collect();
        let (mut equal, mut with_calls, mut of_others, mut other) = (0, 0, 0, 0);
        let mut gaps: BTreeMap<String, usize> = BTreeMap::new();
        for call in graph.macro_calls() {
            if call.place.derives_on().is_none() {
                continue;
            }
            match &call.outcome {
                CallOutcome::Gap(gap) => {
                    *gaps.entry(gap.to_string()).or_default() += 1;
                    continue;
                }
                _ if call.package.is_some() && !recorded.contains(&call.id) => {
                    *gaps.entry("by its rules alone".to_string()).or_default() += 1;
                    continue;
                }
                _ if !recorded.contains(&call.id) => continue,
                _ => {}
            }
            let text = call.made_text.as_deref();
            let text = text.ok_or_else(|| failed(&name, "a derive has no text"))?;
            let made = syn::parse_file(text).map_err(|e| failed(&name, e))?;
            for item in &made.items {
                let own = words_of(item, false);
                let mut left = all.0.iter_mut().filter(|it| !it.is_found);
                match left.find(|it| fits(&own, &it.words)) {
                    Some(found) => {
                        found.is_found = true;
                        equal += 1;
                        with_calls += usize::from(own.contains(&Word::Call));
                    }
                    None if others.0.iter().any(|it| fits(&own, &it.words)) => of_others += 1,
                    None => {
                        other += 1;
                        println!(
                            "{name}\tonly ploke\t{}\t{:?}",
                            call.path.join("::"),
                            call.cfgs
                        );
                        let near = all.0.iter().chain(&others.0);
                        let near = near.max_by_key(|it| same_words(&own, &it.words));
                        if let Some(near) = near {
                            let at = same_words(&own, &near.words);
                            let show = |words: &[Word]| {
                                let here = &words[at.saturating_sub(12)..words.len().min(at + 12)];
                                format!("{here:?}").replace("Is(", "").replace("\")", "\"")
                            };
                            println!("\tploke {}\n\trustc {}", show(&own), show(&near.words));
                        }
                    }
                }
            }
        }
        let left = all.0.iter().filter(|it| !it.is_found && it.is_derived);
        let left: Vec<_> = left.map(|it| &it.header).collect();
        for header in &left {
            println!("{name}\tonly rustc\t{header}");
        }
        for (gap, count) in &gaps {
            println!("{name}\topen\t{count}\t{gap}");
        }
        wrong += other;
        lines.push(format!(
            "{name:<20} {equal:>6} {with_calls:>10} {of_others:>8} {other:>10} {:>10} {:>6}",
            left.len(),
            gaps.values().sum::<usize>(),
        ));
    }
    println!(
        "{:<20} {:>6} {:>10} {:>8} {:>10} {:>10} {:>6}",
        "crate", "equal", "with calls", "in tests", "only ploke", "only rustc", "open"
    );
    lines.iter().for_each(|line| println!("{line}"));
    match wrong {
        0 => Ok(()),
        wrong => Err(failed(format!("{wrong} items"), "rustc does not have them")),
    }
}

#[cfg(test)]
mod tests {
    use super::{fits, words_of};

    fn is_same(ploke: &str, rustc: &str) -> bool {
        let read = |text| syn::parse_str(text).expect("an item");
        fits(
            &words_of(&read(ploke), false),
            &words_of(&read(rustc), true),
        )
    }

    #[test]
    fn only_what_a_call_makes_can_differ() {
        let ploke = "#[a] fn f() { ::std::m!(1); g(b!(), c,); if !(a) {}, }".replace("},", "}");
        for (rustc, is_equal) in [
            ("fn f() { { x + 1; } g(2 * 3, c); if !(a) {} }", true),
            ("fn f() { g(1, c); if !(a) {} }", true),
            ("fn f() { { x } g(2, d); if !(a) {} }", false),
            ("fn f() { { x } g(2, c); if !(b) {} }", false),
            ("fn h() { { x } g(2, c); if !(a) {} }", false),
            ("fn f() { { x } g(2, c); if !(a) {} more() }", false),
        ] {
            assert_eq!(is_same(&ploke, rustc), is_equal, "{rustc}");
        }
        assert!(!is_same("struct A(u8);", "struct A(u8, u8);"));
    }
}
