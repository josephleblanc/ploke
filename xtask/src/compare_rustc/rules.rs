//! `--rules`: whether the rules for the derives of packages that ploke knows ([`ModelledDerive`]) say what those derives made in
//! the build that `cargo xtask record-macros` recorded. The rules give no bodies, so the headers of the impls and of their
//! methods are compared, and the types that are made.

use std::collections::BTreeMap;
use std::path::Path;

use quote::ToTokens;
use syn::Item;
use syn_parser::{DeriveFault, DeriveInput, ModelledDerive};

use super::failed;
use crate::XtaskError;

/// A call of a derive in a file of `cargo xtask record-macros`, as Rust text.
struct Call<'a> {
    package: &'a str,
    name: &'a str,
    input: String,
    /// `None`: the macro panicked.
    made: Option<String>,
}

impl<'a> Call<'a> {
    fn all(text: &'a str) -> Result<Vec<Self>, XtaskError> {
        let mut calls = Vec::new();
        let mut lines = text.lines();
        while let Some(line) = lines.next() {
            let Some(head) = line.strip_prefix("CALL\t") else {
                continue;
            };
            let parts: Vec<_> = head.split('\t').collect();
            let [package, kind, name] = parts[..] else {
                return Err(failed(line, "three parts are expected"));
            };
            let (mut input, mut made) = (String::new(), None);
            for line in lines.by_ref().take_while(|line| *line != "END") {
                match (line, &mut made) {
                    ("IN" | "PANIC", None) => {}
                    ("OUT", None) => made = Some(String::new()),
                    (_, None) => add_word(&mut input, line),
                    (_, Some(made)) => {
                        let word = line.split_once(' ').map(|(_, word)| word);
                        add_word(made, word.ok_or_else(|| failed(line, "no word"))?);
                    }
                }
            }
            if kind == "derive" {
                calls.push(Self {
                    package,
                    name,
                    input,
                    made,
                });
            }
        }
        Ok(calls)
    }
}

/// A line of the recorder, without whose word it is.
fn add_word(text: &mut String, line: &str) {
    let (kind, word) = line.split_once(' ').unwrap_or((line, line));
    match kind {
        // A group without brackets
        "<" | ">" => {}
        "l" => {
            let word = word.replace("\\\\", "\0").replace("\\n", "\n");
            text.push_str(&word.replace("\\r", "\r").replace('\0', "\\"));
            text.push(' ');
        }
        // `'a` is two words
        "j" => text.push_str(word),
        _ => {
            text.push_str(word);
            text.push(' ');
        }
    }
}

/// What an item says to others, in the words of the rules.
fn header_of(mut item: Item, serde: &str) -> String {
    match &mut item {
        Item::Impl(item) => {
            item.attrs.clear();
            for part in &mut item.items {
                if let syn::ImplItem::Fn(method) = part {
                    method.attrs.clear();
                    method.block.stmts.clear();
                }
            }
        }
        Item::Struct(item) => {
            item.attrs.clear();
            for field in &mut item.fields {
                field.attrs.clear();
            }
            if let syn::Fields::Named(fields) = &mut item.fields
                && !fields.named.empty_or_trailing()
            {
                fields.named.push_punct(Default::default());
            }
        }
        _ => {}
    }
    let text = item.to_token_stream().to_string();
    // `__private230`: the number is the patch of the version.
    let mut parts = text.split("__private");
    let first = parts.next().expect("there is always one").to_string();
    let mut text = parts.fold(first, |text, part| {
        text + "__private" + part.trim_start_matches(|letter: char| letter.is_ascii_digit())
    });
    // What a package only passes on has the name that it has in `core`.
    for (theirs, ours) in [
        (
            "_serde :: __private :: Result",
            ":: core :: result :: Result",
        ),
        (
            "_serde :: __private :: Default",
            ":: core :: default :: Default",
        ),
        (":: thiserror :: __private :: Error", "ERROR"),
        (":: core :: error :: Error", "ERROR"),
        (":: std :: error :: Error", "ERROR"),
        ("std :: error :: Error", "ERROR"),
        ("_serde", serde),
        // A lifetime has no other meaning by its name.
        ("'_row", "'a"),
        // A last comma says nothing.
        (", {", "{"),
        (", >", ">"),
        (", )", ")"),
    ] {
        text = text.replace(theirs, ours);
    }
    text
}

/// The impls of built-in derives on an item, which the rules write out: `--derived` compares these.
fn built_in(item: &Item) -> Vec<String> {
    let Item::Struct(item) = item else {
        return Vec::new();
    };
    let mut all = Vec::new();
    for attribute in &item.attrs {
        if attribute.path().is_ident("derive") {
            let names = attribute
                .meta
                .require_list()
                .map(|it| it.tokens.to_string());
            let names = names.expect("rustc took it");
            all.extend(
                names
                    .split(" , ")
                    .map(|name| format!("{name} for {}", item.ident)),
            );
        }
    }
    all
}

/// The items of `text`, sorted. Those in the `const _` of serde stand for themselves.
fn headers(text: &str) -> syn::Result<Vec<String>> {
    let mut all = Vec::new();
    for item in syn::parse_file(text)?.items {
        if let Item::Impl(own) = &item
            && super::derived::is_built_in(own)
        {
            let (_, of, _) = own.trait_.as_ref().expect("a built-in derive has one");
            let name = &of.segments.last().expect("a name").ident;
            all.push(format!("{name} for {}", own.self_ty.to_token_stream()));
            continue;
        }
        let Item::Const(one) = &item else {
            all.extend(built_in(&item));
            all.push(header_of(item, "_serde"));
            continue;
        };
        let syn::Expr::Block(block) = &*one.expr else {
            all.push(header_of(item, "_serde"));
            continue;
        };
        let mut serde = String::from("_serde");
        for statement in &block.block.stmts {
            match statement {
                syn::Stmt::Item(Item::ExternCrate(_)) => serde = ":: serde".to_string(),
                syn::Stmt::Item(Item::Use(line)) => {
                    let path = line.tree.to_token_stream().to_string();
                    serde = path.trim_end_matches(" as _serde").to_string();
                }
                syn::Stmt::Item(item) => all.push(header_of(item.clone(), &serde)),
                // `_serde::__require_serde_not_serde_core!()`, which makes nothing
                _ => {}
            }
        }
    }
    all.sort();
    Ok(all)
}

fn by_rules(derive: ModelledDerive, item: &Item) -> Result<String, DeriveFault> {
    let input = match item {
        Item::Struct(item) => DeriveInput::Struct(item),
        Item::Enum(item) => DeriveInput::Enum(item),
        Item::Union(item) => DeriveInput::Union(item),
        _ => panic!("rustc gives a derive nothing else"),
    };
    // What a `cfg` excludes is gone in the record.
    derive.expand(&ModelledDerive::text_of(input, &|_| true))
}

#[derive(Default)]
struct Counts {
    equal: usize,
    other: usize,
    /// By the fault. Then ploke reads nothing by the rules.
    refused: BTreeMap<String, usize>,
    /// The macro made nothing that can be compared.
    panicked: usize,
}

pub(super) fn compare() -> Result<(), XtaskError> {
    let folder = Path::new("target/ploke-macros");
    let files = std::fs::read_dir(folder).map_err(|e| failed(folder.display(), e))?;
    let mut files: Vec<_> = files
        .map(|file| file.map(|file| file.path()))
        .collect::<Result<_, _>>()
        .map_err(|e| failed(folder.display(), e))?;
    files.retain(|file| file.extension().is_some_and(|end| end == "calls"));
    files.sort();
    let mut found: BTreeMap<String, Counts> = BTreeMap::new();
    for file in files {
        let text = std::fs::read_to_string(&file).map_err(|e| failed(file.display(), e))?;
        for call in Call::all(&text)? {
            let Call { package, name, .. } = call;
            let Some(derive) = ModelledDerive::find(package, name) else {
                continue;
            };
            let counts = found.entry(format!("{package} {name}")).or_default();
            let Some(made) = &call.made else {
                counts.panicked += 1;
                continue;
            };
            let wrong = |error| failed(format!("{package} {name}"), error);
            let item = syn::parse_str(&call.input).map_err(wrong)?;
            match by_rules(derive, &item) {
                Err(fault) => *counts.refused.entry(fault.to_string()).or_default() += 1,
                Ok(text) => {
                    let (rules, record) = (headers(&text), headers(made));
                    let (rules, record) = (rules.map_err(wrong)?, record.map_err(wrong)?);
                    if rules == record {
                        counts.equal += 1;
                        continue;
                    }
                    counts.other += 1;
                    let only = |of: &[String], other: &[String], who: &str| {
                        for one in of.iter().filter(|one| !other.contains(one)) {
                            println!("{package} {name}\tonly {who}\t{one}");
                        }
                    };
                    only(&rules, &record, "rules");
                    only(&record, &rules, "record");
                }
            }
        }
    }
    let mut other = 0;
    println!(
        "{:<40} {:>6} {:>6} {:>8}",
        "derive", "equal", "other", "refused"
    );
    for (derive, counts) in &found {
        let refused: usize = counts.refused.values().sum();
        println!(
            "{derive:<40} {:>6} {:>6} {refused:>8}",
            counts.equal, counts.other
        );
        for (fault, count) in &counts.refused {
            println!("\t{count}\t{fault}");
        }
        if counts.panicked > 0 {
            println!("\t{} panicked", counts.panicked);
        }
        other += counts.other;
    }
    match other {
        0 if found.is_empty() => Err(failed("no derive", "first `cargo xtask record-macros`")),
        0 => Ok(()),
        other => Err(failed(
            format!("{other} calls"),
            "the rules say more or less",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the recorder writes.
    const RECORD: &str = "CALL\tserde_derive 1.0.228\tderive\tSerialize\nIN\ni struct\ni A\np ;\nOUT\n\
        c i impl\nc i _serde\nc j :\nc p :\nc i Serialize\nc i for\n=1 i A\nc {\nc l \"a\\\\n\\n\"\nc }\nEND\n\
        CALL\tother 1.0.0\tbang\tx\nIN\ni a\nPANIC\nEND\n\
        CALL\tother 1.0.0\tderive\tX\nIN\ni struct\nPANIC\nEND\n";

    #[test]
    fn a_record_is_read_as_text() {
        let calls = Call::all(RECORD).expect("a record");
        let calls = calls
            .iter()
            .map(|call| (&*call.input, call.made.as_deref()));
        let made = "impl _serde :: Serialize for A { \"a\\n\n\" } ";
        let wanted = [("struct A ; ", Some(made)), ("struct ", None)];
        assert_eq!(calls.collect::<Vec<_>>(), wanted);
    }

    #[test]
    fn another_header_is_seen() {
        let item = syn::parse_str("struct A<T> { #[serde(skip)] a: T }").expect("an item");
        let rules = by_rules(ModelledDerive::Serialize, &item).expect("rules");
        let rules = headers(&rules).expect("items");
        let made = |bound: &str, method: &str, more: &str| {
            let text = format!(
                "const _: () = {{ extern crate serde as _serde; impl<T> _serde::Serialize for A<T> {bound} {{ \
                 fn {method}<__S>(&self, __serializer: __S) -> _serde::__private228::Result<__S::Ok, __S::Error> \
                 where __S: _serde::Serializer, {{ run() }} }} {more} }};"
            );
            headers(&text).expect("items")
        };
        assert_eq!(rules, made("", "serialize", ""));
        for (bound, method, more) in [
            ("where T: _serde::Serialize", "serialize", ""),
            ("", "other", ""),
            (
                "",
                "serialize",
                "impl Drop for A<u8> { fn drop(&mut self) {} }",
            ),
        ] {
            assert_ne!(rules, made(bound, method, more), "{bound} {method} {more}");
        }
    }
}
