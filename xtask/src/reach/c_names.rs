//! Which packages of a build give the linker a name.
//!
//! Such a name can take the place of a function of C, and C and the compiler ask for names that no source shows: a copy of a large
//! struct runs `memcpy`. So nothing is clear in such a build, whoever calls what (rule 9 in `design-std-bodies.md`, which has the
//! programs that rustc ran). The words are searched in the text of every package, by what [`unsafety`] says of each. Code of C and
//! what a build script tells the linker are not seen.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::sync::Arc;

use quote::ToTokens as _;
use syn::spanned::Spanned as _;
use syn::visit::{self, Visit};
use syn_parser::parser::{BuiltFile, BuiltPackage, BuiltText, TokenStream, TokenTree, Unfollowed};
use syn_parser::{KnownPackages, ParsedWorkspace};

use super::facts::{Gap, Piece, Reason};
use super::unsafety::{NAMING, gives_symbol, is_asm, written};
use crate::XtaskError;
use crate::compare_rustc::failed;

/// The names that the packages of one build give, also if there are none. Only [`Self::search`] makes one, so nobody can say
/// "clear" without having looked.
#[derive(Debug)]
pub struct CNames {
    given: BTreeSet<Given>,
}

/// One reason why nothing is clear.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Given {
    /// Whether the program has it. If not, only a test has.
    is_in_program: bool,
    package: String,
    what: What,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum What {
    Name(Found),
    /// There can be a name, and why nobody knows.
    NotKnown(String),
}

/// A word that gives a name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Found {
    /// `no_mangle`, `global_asm!`
    word: String,
    /// `memcpy`. `None` if the text does not say it beside the word.
    name: Option<String>,
    /// From the folder of the package.
    file: String,
    line: usize,
}

impl CNames {
    /// In all packages of the build of `parsed`, its own too.
    pub fn search(
        parsed: &ParsedWorkspace,
        known: &KnownPackages,
    ) -> Result<Arc<Self>, XtaskError> {
        let members = parsed.crates.iter().map(|one| &one.crate_context);
        let given = known
            .in_build(members, &NAMING, given_by)
            .map_err(|error| failed("the packages of the build", error))?;
        let mut given: BTreeSet<_> = given.into_iter().flatten().collect();
        // A member is read once more with its tests.
        let in_program = given.iter().filter(|one| one.is_in_program).cloned();
        for mut one in in_program.collect::<Vec<_>>() {
            one.is_in_program = false;
            given.remove(&one);
        }
        Ok(Arc::new(Self { given }))
    }

    /// For facts that a test writes down.
    #[cfg(test)]
    pub fn of_no_build() -> Arc<Self> {
        let given = BTreeSet::new();
        Arc::new(Self { given })
    }

    /// Why this piece is not clear, whatever it runs. What only a test links does not count for what is none.
    pub fn gap_of(&self, piece: &Piece) -> Option<Gap> {
        let counts = |one: &&Given| one.is_in_program || piece.is_test;
        let mut all = self.given.iter().filter(counts);
        let first = all.next()?.text();
        let name = match all.count() {
            0 => first,
            more => format!("{first}, and {more} more"),
        };
        Some(Gap {
            reason: Reason::LinkerName,
            name,
            line: piece.line,
        })
    }

    /// Each name that is given, as the item is called in the source if the word says so, and what there is to say of it.
    pub fn names(&self) -> impl Iterator<Item = (Option<&str>, String)> {
        self.given.iter().filter_map(|one| match &one.what {
            What::Name(found) => {
                let is_item = found.word != "export_name";
                let name = found.name.as_deref().filter(|_| is_item);
                Some((name, one.text()))
            }
            What::NotKnown(_) => None,
        })
    }

    /// For a report. Empty if there are none.
    pub fn text(&self) -> String {
        let mut text = String::new();
        for (is_in_program, title) in [
            (true, "Names for the linker. Nothing is clear in this build"),
            (
                false,
                "Names for the linker in tests alone. No test is clear in this build",
            ),
        ] {
            let all = self.given.iter();
            let mut all = all
                .filter(|one| one.is_in_program == is_in_program)
                .peekable();
            if all.peek().is_some() {
                let _ = writeln!(text, "{title}:");
            }
            for one in all {
                let _ = writeln!(text, "  {}", one.text());
            }
        }
        text
    }
}

impl Given {
    fn text(&self) -> String {
        let package = &self.package;
        match &self.what {
            What::Name(Found {
                word,
                name,
                file,
                line,
            }) => {
                let name = name.as_deref().unwrap_or("a name that is not read");
                format!("`{package}` gives {name} by `{word}` ({file}:{line})")
            }
            What::NotKnown(why) => format!("`{package}` can give one: {why}"),
        }
    }
}

fn given_by(package: &BuiltPackage) -> Vec<Given> {
    let given = |what| Given {
        is_in_program: package.is_in_program,
        package: package.name.clone(),
        what,
    };
    let macros = Macros {
        package,
        can_define: OnceCell::new(),
    };
    let files = package.files.iter();
    let found = files.flat_map(|file| found_in(file, package, &macros));
    let mut all: Vec<_> = found.map(|one| given(What::Name(one))).collect();
    for file in &package.beside {
        // Nobody knows whether the build reads this file.
        all.extend(found_in(file, package, &macros).into_iter().map(|one| {
            let name = one.name.as_deref().unwrap_or("a name");
            let why = format!(
                "{name} by `{}` in `{}`, of which nobody knows whether it is read",
                one.word, one.file
            );
            given(What::NotKnown(why))
        }));
    }
    all.extend(package.unfollowed.iter().filter_map(|why| match why {
        // Then the other files of the package are in `beside`.
        Unfollowed::InPackage(_) => None,
        Unfollowed::Anywhere(why) => Some(given(What::NotKnown(why.clone()))),
    }));
    all
}

fn found_in(file: &BuiltFile, package: &BuiltPackage, macros: &Macros) -> Vec<Found> {
    let path = file.path.strip_prefix(&package.folder);
    let mut finder = Finder {
        makes_code: package.makes_code,
        file: path.unwrap_or(&file.path).display().to_string(),
        item: None,
        macros,
        found: Vec::new(),
    };
    match &file.text {
        BuiltText::File(text) => finder.visit_file(text),
        BuiltText::Tokens(tokens) => finder.tokens(tokens.clone()),
        BuiltText::Text(text) => finder.unread(text, 1),
    }
    finder.found
}

/// The macros that a package writes with `macro_rules!`, wherever they stand. Read when somebody asks.
struct Macros<'a> {
    package: &'a BuiltPackage,
    /// By name, whether a text in it can define a symbol if it is assembly. Of several with one name the worst counts.
    can_define: OnceCell<HashMap<String, bool>>,
}

impl Macros<'_> {
    /// Whether the text that this one makes defines no symbol.
    fn is_calm(&self, name: &str) -> bool {
        let all = self.can_define.get_or_init(|| {
            let mut all = HashMap::new();
            for file in self.package.files.iter().chain(&self.package.beside) {
                match &file.text {
                    BuiltText::File(text) => read_macros(text.to_token_stream(), &mut all),
                    BuiltText::Tokens(tokens) => read_macros(tokens.clone(), &mut all),
                    BuiltText::Text(_) => {}
                }
            }
            all
        });
        all.get(name) == Some(&false)
    }
}

struct Finder<'a> {
    makes_code: bool,
    file: String,
    /// The name of the item around.
    item: Option<String>,
    macros: &'a Macros<'a>,
    found: Vec<Found>,
}

impl Finder<'_> {
    fn push(&mut self, word: &str, name: Option<String>, line: usize) {
        self.found.push(Found {
            word: word.to_string(),
            name,
            file: self.file.clone(),
            line,
        });
    }

    /// A text that is no Rust by itself.
    fn unread(&mut self, text: &str, line: usize) {
        let mut words = NAMING.iter().filter(|word| **word != "asm");
        if let Some(word) = words.find(|word| text.contains(**word)) {
            self.push(word, None, line);
        }
    }

    /// A text of a package that writes code.
    fn text(&mut self, text: &str, line: usize) {
        if !self.makes_code || !NAMING.iter().any(|word| text.contains(word)) {
            return;
        }
        match text.parse() {
            Ok(tokens) => self.tokens(tokens),
            Err(_) => self.unread(text, line),
        }
    }

    fn renamed(&mut self, tree: &syn::UseTree) {
        match tree {
            syn::UseTree::Rename(one) => {
                let word = one.ident.to_string();
                if is_asm(&word) {
                    self.assembly(&word, None, one.ident.span().start().line);
                }
            }
            syn::UseTree::Group(group) => group.items.iter().for_each(|one| self.renamed(one)),
            syn::UseTree::Path(_) | syn::UseTree::Name(_) | syn::UseTree::Glob(_) => {}
        }
    }

    fn meta(&mut self, meta: &syn::Meta) {
        let path = written(meta.path());
        let line = meta.span().start().line;
        match meta {
            _ if gives_symbol(&path) => {
                let name = match meta {
                    syn::Meta::NameValue(value) if path == "export_name" => match &value.value {
                        syn::Expr::Lit(syn::ExprLit {
                            lit: syn::Lit::Str(name),
                            ..
                        }) => Some(name.value()),
                        _ => None,
                    },
                    _ => self.item.clone(),
                };
                self.push(&path, name, line);
            }
            _ if path == "doc" || path == "cfg" => {}
            syn::Meta::Path(_) => {}
            // `#[unsafe(no_mangle)]`, a `cfg_attr` that nobody could decide, and what an attribute macro is given
            syn::Meta::List(list) => {
                let parser =
                    syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated;
                match path == "unsafe" || path == "cfg_attr" {
                    true => match list.parse_args_with(parser) {
                        Ok(inner) => inner.iter().for_each(|one| self.meta(one)),
                        Err(_) => self.tokens(list.tokens.clone()),
                    },
                    false => self.tokens(list.tokens.clone()),
                }
            }
            syn::Meta::NameValue(value) => self.visit_expr(&value.value),
        }
    }

    /// What a macro is given or made of. A word counts wherever it stands, since the macro can put it into an attribute.
    fn tokens(&mut self, tokens: TokenStream) {
        let tokens: Vec<_> = tokens.into_iter().collect();
        for (at, token) in tokens.iter().enumerate() {
            let line = token.span().start().line;
            match token {
                TokenTree::Group(group) => {
                    // `#[no_mangle] fn memcpy`: the name stands after the brackets.
                    let outer = self.item.clone();
                    let name = item_after(&tokens[at + 1..]).or_else(|| outer.clone());
                    self.inside(name, |finder| finder.tokens(group.stream()));
                }
                TokenTree::Literal(one) => {
                    if let Ok(text) = syn::parse_str::<syn::LitStr>(&one.to_string()) {
                        self.text(&text.value(), line);
                    }
                }
                TokenTree::Ident(word) => {
                    let word = word.to_string();
                    let word = word.trim_start_matches("r#");
                    let given = match (tokens.get(at + 1), tokens.get(at + 2)) {
                        (Some(TokenTree::Punct(sign)), Some(TokenTree::Group(given)))
                            if sign.as_char() == '!' =>
                        {
                            Some(given.stream())
                        }
                        _ => None,
                    };
                    if gives_symbol(word) {
                        self.push(word, self.name_after(word, &tokens[at + 1..]), line);
                    } else if is_asm(word) {
                        let is_renamed = matches!(tokens.get(at + 1), Some(TokenTree::Ident(next)) if next == "as");
                        // `asm` alone is a module, a folder or a file as often as the macro.
                        if given.is_some() || is_renamed || word != "asm" {
                            self.assembly(word, given, line);
                        }
                    } else if at > 0
                        && matches!(&tokens[at - 1], TokenTree::Punct(sign) if sign.as_char() == '$')
                        && given.is_some_and(has_defining_text)
                    {
                        // `$name!("..")` in a macro that gets `asm` as the name
                        self.push(&format!("${word}!"), None, line);
                    }
                }
                TokenTree::Punct(_) => {}
            }
        }
    }

    /// `given`: what stands in the brackets, `None` if the name of the macro is only handed on.
    fn assembly(&mut self, word: &str, given: Option<TokenStream>, line: usize) {
        let is_inline = word != "global_asm";
        if is_inline && given.is_some_and(|given| !self.can_define(given)) {
            return;
        }
        self.push(&format!("{word}!"), None, line);
    }

    /// The name for a word among the tokens of a macro.
    fn name_after(&self, word: &str, tokens: &[TokenTree]) -> Option<String> {
        if word == "export_name" {
            let text = tokens.get(1)?.to_string();
            return Some(syn::parse_str::<syn::LitStr>(&text).ok()?.value());
        }
        item_after(tokens).or_else(|| self.item.clone())
    }

    /// Goes into an item with its name.
    fn inside(&mut self, name: Option<String>, visit: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.item, name);
        visit(self);
        self.item = outer;
    }
}

/// The next `fn memcpy` or `static errno`.
fn item_after(tokens: &[TokenTree]) -> Option<String> {
    let is = |token: &TokenTree, word: &str| matches!(token, TokenTree::Ident(one) if one == word);
    let at = tokens
        .iter()
        .position(|one| is(one, "fn") || is(one, "static"))?;
    let mut names = tokens[at + 1..].iter().skip_while(|one| is(one, "mut"));
    match names.next()? {
        TokenTree::Ident(name) => Some(name.to_string()),
        _ => None,
    }
}

/// Whether a text in it can define a symbol if it is assembly.
fn has_defining_text(tokens: TokenStream) -> bool {
    tokens.into_iter().any(|token| match token {
        TokenTree::Group(group) => has_defining_text(group.stream()),
        TokenTree::Literal(one) => {
            syn::parse_str::<syn::LitStr>(&one.to_string()).is_ok_and(|text| defines(&text.value()))
        }
        TokenTree::Ident(_) | TokenTree::Punct(_) => false,
    })
}

fn read_macros(tokens: TokenStream, macros: &mut HashMap<String, bool>) {
    let tokens: Vec<_> = tokens.into_iter().collect();
    for (at, token) in tokens.iter().enumerate() {
        if let TokenTree::Group(group) = token {
            read_macros(group.stream(), macros);
        }
        if let (TokenTree::Ident(word), Some(TokenTree::Ident(name)), Some(TokenTree::Group(rules))) =
            (token, tokens.get(at + 2), tokens.get(at + 3))
            && word == "macro_rules"
        {
            let is_closed = !calls_any(rules.stream());
            *macros.entry(name.to_string()).or_default() |=
                !is_closed || has_defining_text(rules.stream());
        }
    }
}

/// Whether nothing but literals stands there, with commas between them.
fn has_only_texts(tokens: TokenStream) -> bool {
    tokens.into_iter().all(|token| match token {
        TokenTree::Literal(_) => true,
        TokenTree::Punct(sign) => sign.as_char() == ',',
        TokenTree::Group(_) | TokenTree::Ident(_) => false,
    })
}

/// Whether a macro is called in there. Its text can be anywhere.
fn calls_any(tokens: TokenStream) -> bool {
    let tokens: Vec<_> = tokens.into_iter().collect();
    tokens.iter().enumerate().any(|(at, token)| match token {
        TokenTree::Group(group) => calls_any(group.stream()),
        TokenTree::Punct(sign) => {
            sign.as_char() == '!'
                && at > 0
                && matches!(tokens[at - 1], TokenTree::Ident(_))
                && matches!(tokens.get(at + 1), Some(TokenTree::Group(_)))
        }
        TokenTree::Ident(_) | TokenTree::Literal(_) => false,
    })
}

impl Finder<'_> {
    /// Whether the text of an `asm!` can define a symbol. rustc takes it: only a lint speaks against labels with a name
    /// (`named_asm_labels`, `compiler/rustc_lint/src/builtin.rs`).
    fn can_define(&self, given: TokenStream) -> bool {
        use syn::parse::Parser as _;
        let parser =
            syn::punctuated::Punctuated::<TokenStream, syn::Token![,]>::parse_terminated_with;
        let argument = |input: syn::parse::ParseStream| {
            let mut all = TokenStream::new();
            while !input.is_empty() && !input.peek(syn::Token![,]) {
                all.extend([input.parse::<TokenTree>()?]);
            }
            Ok(all)
        };
        let Ok(arguments) =
            (|input: syn::parse::ParseStream| parser(input, argument)).parse2(given)
        else {
            return true;
        };
        for argument in arguments {
            let all: Vec<_> = argument.into_iter().collect();
            match &all[..] {
                [] => {}
                [one] if syn::parse_str::<syn::LitStr>(&one.to_string()).is_ok() => {
                    let text = syn::parse_str::<syn::LitStr>(&one.to_string());
                    if text.is_ok_and(|text| defines(&text.value())) {
                        return true;
                    }
                }
                // The operands come after all texts: `in(reg) x`, `x = out(reg) y`, `options(..)`, `clobber_abi(..)`.
                [TokenTree::Ident(_), TokenTree::Group(_), ..] => return false,
                [TokenTree::Ident(_), TokenTree::Punct(sign), ..] if sign.as_char() == '=' => {
                    return false;
                }
                [TokenTree::Ident(word), ..]
                    if word == "const" || word == "sym" || word == "label" =>
                {
                    return false;
                }
                // A text that a macro makes: one of this package, or `concat!`, if nothing but texts is in it.
                [
                    TokenTree::Ident(name),
                    TokenTree::Punct(sign),
                    TokenTree::Group(given),
                ] if sign.as_char() == '!' => {
                    let is_known = match &name.to_string()[..] {
                        "concat" => true,
                        name => self.macros.is_calm(name),
                    };
                    if !is_known
                        || !has_only_texts(given.stream())
                        || has_defining_text(given.stream())
                    {
                        return true;
                    }
                }
                _ => return true,
            }
        }
        false
    }
}

/// Whether one of these lines of assembly can define a symbol: a label that is no number, a directive that is not known to be
/// harmless, or `name = value`.
fn defines(text: &str) -> bool {
    // A `/*` in a text or in another comment begins none.
    if text.contains("/*") && ["\"", "'", "//", "#"].iter().any(|one| text.contains(one)) {
        return true;
    }
    let mut left = String::new();
    let mut rest = text;
    while let Some((before, comment)) = rest.split_once("/*") {
        left += before;
        // Without an end it reaches into the next text.
        let Some((_, after)) = comment.split_once("*/") else {
            return true;
        };
        left.push(' ');
        rest = after;
    }
    left += rest;
    /// About places, sections, data and how the text is read.
    const HARMLESS: [&str; 24] = [
        "align",
        "ascii",
        "asciz",
        "att_syntax",
        "balign",
        "byte",
        "code32",
        "code64",
        "insn",
        "intel_syntax",
        "long",
        "p2align",
        "popsection",
        "previous",
        "pushsection",
        "quad",
        "section",
        "short",
        "skip",
        "string",
        "text",
        "word",
        "zero",
        "data",
    ];
    left.split(['\n', '\r', ';']).any(|line| {
        let mut rest = line.trim();
        // `2: jmp 2b`
        while let Some((label, after)) = rest.split_once(':') {
            if label.is_empty() || !label.chars().all(|one| one.is_ascii_digit()) {
                break;
            }
            rest = after.trim();
        }
        if rest.is_empty() || rest.starts_with("//") || rest.starts_with('#') {
            return false;
        }
        let end = rest.find(|one: char| one.is_whitespace() || one == ':' || one == '=');
        let (word, after) = rest.split_at(end.unwrap_or(rest.len()));
        let after = after.trim_start();
        if after.starts_with(':') || after.starts_with('=') {
            return true;
        }
        match word.strip_prefix('.') {
            // `.set noreorder` of MIPS is a mode. With a comma it gives a value to a name.
            Some("set") => after.contains(','),
            Some(directive) => !(HARMLESS.contains(&directive) || directive.starts_with("cfi_")),
            None => !word.starts_with(|one: char| one.is_ascii_alphabetic() || one == '{'),
        }
    })
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_attribute(&mut self, attribute: &'a syn::Attribute) {
        self.meta(&attribute.meta);
    }

    fn visit_item(&mut self, item: &'a syn::Item) {
        let name = match item {
            syn::Item::Fn(one) => Some(&one.sig.ident),
            syn::Item::Static(one) => Some(&one.ident),
            syn::Item::Verbatim(tokens) => return self.tokens(tokens.clone()),
            _ => None,
        };
        let name = name.map(ToString::to_string);
        self.inside(name, |finder| visit::visit_item(finder, item));
    }

    fn visit_impl_item(&mut self, item: &'a syn::ImplItem) {
        let name = match item {
            syn::ImplItem::Fn(one) => Some(one.sig.ident.to_string()),
            syn::ImplItem::Verbatim(tokens) => return self.tokens(tokens.clone()),
            _ => None,
        };
        self.inside(name, |finder| visit::visit_impl_item(finder, item));
    }

    fn visit_trait_item(&mut self, item: &'a syn::TraitItem) {
        let name = match item {
            syn::TraitItem::Fn(one) => Some(one.sig.ident.to_string()),
            syn::TraitItem::Verbatim(tokens) => return self.tokens(tokens.clone()),
            _ => None,
        };
        self.inside(name, |finder| visit::visit_trait_item(finder, item));
    }

    fn visit_foreign_item(&mut self, item: &'a syn::ForeignItem) {
        let name = match item {
            syn::ForeignItem::Fn(one) => Some(one.sig.ident.to_string()),
            syn::ForeignItem::Static(one) => Some(one.ident.to_string()),
            syn::ForeignItem::Verbatim(tokens) => return self.tokens(tokens.clone()),
            _ => None,
        };
        self.inside(name, |finder| visit::visit_foreign_item(finder, item));
    }

    fn visit_expr(&mut self, expr: &'a syn::Expr) {
        if let syn::Expr::Verbatim(tokens) = expr {
            self.tokens(tokens.clone());
        }
        visit::visit_expr(self, expr);
    }

    fn visit_macro(&mut self, call: &'a syn::Macro) {
        let path = written(&call.path);
        if is_asm(&path) {
            let word = path.rsplit("::").next().unwrap_or(&path);
            let line = call.span().start().line;
            self.assembly(word, Some(call.tokens.clone()), line);
        }
        self.tokens(call.tokens.clone());
    }

    /// `use std::arch::global_asm as other;`, also with `{..}` around it. `use self::asm as other;` is about a module.
    fn visit_use_path(&mut self, one: &'a syn::UsePath) {
        if one.ident == "arch" {
            self.renamed(&one.tree);
        }
        visit::visit_use_path(self, one);
    }

    fn visit_lit_str(&mut self, text: &'a syn::LitStr) {
        self.text(&text.value(), text.span().start().line);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use ploke_core::Answer;

    use super::*;
    use crate::compare_rustc::reach::write_case;
    use crate::reach::facts::PieceKind;
    use crate::reach::lists::Forbidden;

    /// What the search says of a program, as `tests/rustc_reach` writes them: a line for each name, with a `t` before it if only
    /// tests have it.
    fn said(files: &str) -> Vec<String> {
        let folder = tempfile::tempdir().expect("a folder");
        write_case(folder.path(), files).expect("the files");
        let known = crate::std_record::known_packages().expect("the packages");
        let facts = crate::reach::facts_with(folder.path(), &Forbidden::default(), known);
        let facts = facts.expect("the program is read");
        let given = facts.c_names.given.iter();
        let text = |one: &Given| match one.is_in_program {
            true => one.text(),
            false => format!("t {}", one.text()),
        };
        let root = folder.path().display().to_string();
        given.map(|one| text(one).replace(&root, "...")).collect()
    }

    /// What each program of `linker_names.txt` has to say, by package, word and name: a verdict alone could come from another gap.
    const NAMED: [(&str, &[&str]); 33] = [
        (
            "bottom_calloc_asked_by_c",
            &["`app` gives calloc by `no_mangle` (src/main.rs:3)"],
        ),
        (
            "bottom_getpid_assembly",
            &[
                "`app` gives a name that is not read by `global_asm!` (src/main.rs:2)",
                "`app` gives h3_asm_door by `no_mangle` (src/main.rs:3)",
            ],
        ),
        (
            "bottom_getpid_replaced",
            &["`app` gives getpid by `no_mangle` (src/main.rs:2)"],
        ),
        (
            "bottom_getpid_replaced_by_name",
            &["`app` gives getpid by `export_name` (src/main.rs:2)"],
        ),
        (
            "bottom_memcpy_replaced",
            &["`app` gives memcpy by `no_mangle` (src/main.rs:3)"],
        ),
        (
            "bottom_name_replaced",
            &["`app` gives getenv by `no_mangle` (src/main.rs:2)"],
        ),
        (
            "bottom_unwinder_asks",
            &["`app` gives _dl_find_object by `no_mangle` (src/main.rs:3)"],
        ),
        (
            "linker_asm_in_code",
            &["`far` gives a name that is not read by `asm!` (src/lib.rs:6)"],
        ),
        (
            "linker_by_a_script",
            &["`far` can give one: no result of the build script is saved"],
        ),
        (
            "linker_cfg_attr_on",
            &["`far` gives memcpy by `no_mangle` (src/lib.rs:5)"],
        ),
        (
            "linker_export_name",
            &["`far` gives memcpy by `export_name` (src/lib.rs:5)"],
        ),
        (
            "linker_feature_on",
            &["`far` gives memcpy by `no_mangle` (src/loud.rs:1)"],
        ),
        (
            "linker_global_asm",
            &["`far` gives a name that is not read by `global_asm!` (src/lib.rs:5)"],
        ),
        (
            "linker_in_code",
            &["`far` gives memcpy by `no_mangle` (src/lib.rs:5)"],
        ),
        (
            "linker_included",
            &["`far` gives memcpy by `no_mangle` (src/more.in:1)"],
        ),
        (
            "linker_macro_of_the_package",
            &["`far` gives memcpy by `no_mangle` (src/lib.rs:5)"],
        ),
        (
            "linker_method",
            &["`far` gives memcpy by `no_mangle` (src/lib.rs:6)"],
        ),
        (
            "linker_module_elsewhere",
            &["`far` gives memcpy by `no_mangle` (.../near/memory.rs:1)"],
        ),
        (
            "linker_no_mangle",
            &["`far` gives memcpy by `no_mangle` (src/lib.rs:5)"],
        ),
        (
            "linker_private_module",
            &["`far` gives memcpy by `no_mangle` (src/lib.rs:5)"],
        ),
        (
            "linker_proc_macro",
            &["`mac` gives memcpy by `no_mangle` (src/lib.rs:1)"],
        ),
        (
            "linker_unsafe_no_mangle",
            &["`far` gives memcpy by `no_mangle` (src/lib.rs:5)"],
        ),
        (
            "linker_word_for_a_macro",
            &["`far` gives a name that is not read by `no_mangle` (src/lib.rs:6)"],
        ),
        ("quiet_linker_asm_without_a_name", &[]),
        ("quiet_linker_cfg_off", &[]),
        ("quiet_linker_feature_off", &[]),
        ("quiet_linker_file_that_nobody_reads", &[]),
        (
            "quiet_linker_macro_never_called",
            &["`far` gives memcpy by `no_mangle` (src/lib.rs:5)"],
        ),
        ("quiet_linker_only_asks", &[]),
        (
            "quiet_linker_only_tests_use",
            &["t `far` gives memcpy by `no_mangle` (src/lib.rs:5)"],
        ),
        ("quiet_linker_optional_package", &[]),
        (
            "quiet_linker_package_beside",
            &["`far` gives memcpy by `no_mangle` (src/lib.rs:5)"],
        ),
        ("quiet_linker_text", &[]),
    ];

    #[test]
    fn each_program_says_which_package_gives_which_name() {
        let file =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/rustc_reach/linker_names.txt");
        let text = std::fs::read_to_string(file).expect("the programs");
        let cases = text.split("\n== ").skip(1);
        let cases = cases.map(|case| case.split_once('\n').expect("a case"));
        let found: BTreeMap<_, _> = cases.map(|(name, files)| (name, said(files))).collect();
        assert!(
            found.keys().eq(NAMED.iter().map(|(name, _)| name)),
            "{:?}",
            found.keys()
        );
        for (name, expected) in NAMED {
            assert_said(&found[name], expected, name);
        }
    }

    /// `expected`: how each line begins.
    fn assert_said(found: &[String], expected: &[&str], of: &str) {
        let is_same = found.len() == expected.len()
            && found
                .iter()
                .zip(expected)
                .all(|(found, expected)| found.starts_with(expected));
        assert!(is_same, "{of}: {found:#?}");
    }

    /// Without the line `exclude` the packages below it would be members, whose tests count too.
    const APP: &str = "--- src/main.rs\nfn main() {}\n--- Cargo.toml\n[package]\nname = \"app\"\nversion = \"0.1.0\"\n\
        edition = \"2021\"\n[workspace]\nexclude = [\"far\", \"cfg-if\"]\n[dependencies]\n";

    /// A program with a package `far` of these files. `needs`: the dependencies of `far`.
    fn far(needs: &str, files: &str) -> Vec<String> {
        said(&format!(
            "{APP}far = {{ path = \"far\" }}\n--- far/Cargo.toml\n[package]\nname = \"far\"\nversion = \"0.1.0\"\n\
             edition = \"2021\"\n[dependencies]\n{needs}\n{files}"
        ))
    }

    const WORD: &str = "#[no_mangle] fn memcpy() {}";

    /// Which files of a package are read. rustc reads each of those that are named here, and none of the others.
    #[test]
    fn a_file_counts_if_something_can_lead_to_it() {
        let in_file = |file: &str| format!("`far` gives memcpy by `no_mangle` ({file}:1)");
        let open = |file: &str| {
            format!("`far` can give one: memcpy by `no_mangle` in `{file}`, of which nobody knows")
        };
        let cases = [
            (
                "mod a { mod b; }",
                "src/a/b.rs",
                Some(in_file("src/a/b.rs")),
            ),
            (
                "mod a { #[path = \"c.rs\"] mod b; }",
                "src/a/c.rs",
                Some(in_file("src/a/c.rs")),
            ),
            ("mod r#fn;", "src/fn.rs", Some(in_file("src/fn.rs"))),
            ("fn f() { mod b; }", "src/b.rs", Some(in_file("src/b.rs"))),
            ("include!(\"b.rs\");", "src/b.rs", Some(in_file("src/b.rs"))),
            (
                "macro_rules! m { () => { mod b; } } m!();",
                "src/b.rs",
                Some(in_file("src/b.rs")),
            ),
            // A name that a macro puts in its place
            (
                "macro_rules! m { ($n:ident) => { mod $n; } } m!(b);",
                "src/b.rs",
                Some(open("src/b.rs")),
            ),
            (
                "macro_rules! m { ($n:expr) => { include!($n); } } m!(\"b.rs\");",
                "src/b.rs",
                Some(open("src/b.rs")),
            ),
            // A macro of somebody else
            ("other::load! { b }", "src/b.rs", Some(open("src/b.rs"))),
            (
                "other::load! { \"src/b.rs\" }",
                "src/b.rs",
                Some(open("src/b.rs")),
            ),
            ("other::load! { }", "src/b.rs", Some(open("src/b.rs"))),
            ("other::load! { c }", "src/b.rs", None),
            (
                "other::load! { mod b; }",
                "src/b.rs",
                Some(in_file("src/b.rs")),
            ),
            // Left out
            ("#[cfg(windows)] mod b;", "src/b.rs", None),
            ("#[cfg(test)] mod b;", "src/b.rs", None),
            ("#[cfg(windows)] mod a { mod b; }", "src/a/b.rs", None),
            ("#![cfg(windows)] mod b;", "src/b.rs", None),
            ("#[cfg(windows)] mod b; other::load! { }", "src/b.rs", None),
            ("", "tests/b.rs", None),
            ("", "examples/b.rs", None),
        ];
        for (library, file, expected) in cases {
            let found = far(
                "",
                &format!("--- far/src/lib.rs\n{library}\n--- far/{file}\n{WORD}\n"),
            );
            let expected: Vec<_> = expected.iter().map(String::as_str).collect();
            assert_said(&found, &expected, library);
        }
        // What the macro leads to leads on.
        let files = format!(
            "--- far/src/lib.rs\nother::load! {{ b }}\n--- far/src/b.rs\nmod c;\n--- far/src/b/c.rs\n{WORD}\n"
        );
        assert_said(
            &far("", &files),
            &[&open("src/b/c.rs")],
            "a file behind another",
        );
    }

    /// A condition counts as left out only if no build of this program on this platform has it.
    #[test]
    fn what_no_build_has_is_left_out() {
        let cases = [
            ("#[cfg(unix)] ", true),
            ("#[cfg(not(unix))] ", false),
            ("#[cfg(all(unix, feature = \"loud\"))] ", false),
            ("#[cfg(any(unix, feature = \"loud\"))] ", true),
            ("#[cfg(debug_assertions)] ", true),
            ("#[cfg(not(debug_assertions))] ", true),
            ("#[cfg(panic = \"abort\")] ", true),
            ("#[cfg(target_feature = \"avx2\")] ", true),
            ("#[cfg(test)] ", false),
            ("#[cfg_attr(windows, cfg(unix))] ", true),
            ("#[cfg_attr(unix, cfg(windows))] ", false),
        ];
        for (condition, is_there) in cases {
            let found = far("", &format!("--- far/src/lib.rs\n{condition}{WORD}\n"));
            assert_eq!(!found.is_empty(), is_there, "{condition}: {found:?}");
            let inside = format!(
                "--- far/src/lib.rs\nstruct S; impl S {{ fn f() {{ {condition}{WORD} }} }}\n"
            );
            assert_eq!(
                !far("", &inside).is_empty(),
                is_there,
                "{condition} in code"
            );
        }
    }

    /// `cfg_if!` of the package with this name decides by the first condition that holds.
    #[test]
    fn the_branches_of_cfg_if_are_read_as_conditions() {
        let cfg_if = "--- cfg-if/Cargo.toml\n[package]\nname = \"cfg-if\"\nversion = \"1.0.0\"\n--- cfg-if/src/lib.rs\n";
        let needs = "cfg-if = { path = \"../cfg-if\" }";
        let cases = [
            ("if #[cfg(unix)] { WORD } else { }", true),
            ("if #[cfg(windows)] { WORD } else { }", false),
            ("if #[cfg(unix)] { } else { WORD }", false),
            ("if #[cfg(windows)] { } else { WORD }", true),
            (
                "if #[cfg(windows)] { } else if #[cfg(unix)] { WORD } else { }",
                true,
            ),
            (
                "if #[cfg(unix)] { } else if #[cfg(unix)] { WORD } else { }",
                false,
            ),
            (
                "if #[cfg(debug_assertions)] { } else if #[cfg(unix)] { WORD }",
                true,
            ),
            (
                "if #[cfg(unix)] { fn f() { if a { } else { } WORD } }",
                true,
            ),
        ];
        for (branches, is_there) in cases {
            let branches = branches.replace("WORD", WORD);
            let library = format!("--- far/src/lib.rs\ncfg_if::cfg_if! {{ {branches} }}\n");
            let found = far(needs, &format!("{library}{cfg_if}"));
            assert_eq!(!found.is_empty(), is_there, "{branches}: {found:?}");
            // Of another macro with this name nobody knows what it does.
            assert!(!far("", &library).is_empty(), "{branches}");
            let own = format!("{library}macro_rules! cfg_if {{ ($($a:tt)*) => {{ }} }}\n");
            assert!(
                !far(needs, &format!("{own}{cfg_if}")).is_empty(),
                "{branches}"
            );
        }
    }

    /// Each package counts where it is linked: its name for the program, or for the tests alone.
    #[test]
    fn each_package_of_the_build_is_asked() {
        let word = format!("--- far/src/lib.rs\n{WORD}\n");
        let manifest = "--- far/Cargo.toml\n[package]\nname = \"far\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        let for_tests = APP.replace("[dependencies]", "[dev-dependencies]");
        let far = "`far` gives memcpy by `no_mangle` (src/lib.rs:1)";
        let in_tests = format!("t {far}");
        // A package without its own tests, and a member with them
        let own = format!("{APP}--- tests/all.rs\n{WORD}\n");
        assert_said(
            &said(&own),
            &["t `app` gives memcpy by `no_mangle` (tests/all.rs:1)"],
            "a test of the program",
        );
        for (app, expected) in [(APP, far), (&for_tests[..], &in_tests[..])] {
            let files = format!("{}far = {{ path = \"far\" }}\n{manifest}{word}", app);
            assert_said(&said(&files), &[expected], app);
        }
        // A member is read with what its tests have, and one that the program does not link counts too.
        let member = APP.replace("exclude = [\"far\", \"cfg-if\"]", "members = [\"far\"]");
        let files = format!("{member}{manifest}--- far/src/lib.rs\n#[cfg(test)] {WORD}\n");
        assert_said(&said(&files), &[&in_tests], "the tests of a member");
        assert_said(
            &said(&format!("{member}{manifest}{word}")),
            &[far],
            "a member",
        );
        // Neither on disk nor in a lock file
        for (app, sign) in [(APP, ""), (&for_tests[..], "t ")] {
            let expected =
                format!("{sign}`nowhere-to-be-found` can give one: it is not on this machine");
            assert_said(
                &said(&format!("{app}nowhere-to-be-found = \"1\"\n")),
                &[&expected],
                app,
            );
        }
        // A file that is no Rust, which rustc refuses
        let files = format!(
            "{APP}far = {{ path = \"far\" }}\n{manifest}--- far/src/lib.rs\n#[no_mangle] fn \"\n"
        );
        assert!(!said(&files).is_empty());
    }

    /// A name that only tests link takes the word "clear" from tests alone.
    #[test]
    fn a_name_of_the_tests_counts_for_tests() {
        let given = |is_in_program| Given {
            is_in_program,
            package: "far".to_string(),
            what: What::NotKnown("why".to_string()),
        };
        let names = |all: &[bool]| CNames {
            given: all.iter().map(|one| given(*one)).collect(),
        };
        let gap = |all: &[bool], is_test| {
            let piece = Piece {
                kind: PieceKind::Function,
                package: "app".into(),
                path: "app::start".into(),
                file: "src/main.rs".into(),
                line: 1,
                is_test,
                closure: None,
                can_panic: false,
                refusals: Vec::new(),
                runs: Answer::new(Vec::new(), Vec::new()),
            };
            names(all).gap_of(&piece).map(|gap| (gap.reason, gap.name))
        };
        let one = Some((Reason::LinkerName, "`far` can give one: why".to_string()));
        assert_eq!(gap(&[], true), None);
        assert_eq!(gap(&[false], false), None);
        assert_eq!(gap(&[false], true), one);
        assert_eq!(gap(&[true], false), one);
        let both = one.map(|(reason, name)| (reason, format!("{name}, and 1 more")));
        assert_eq!(gap(&[true, false], true), both);
    }

    /// A text in `asm!` with a label that has a name defines it: with the lint `named_asm_labels` off rustc 1.101.0 takes each
    /// of the first, and the linker sees the name.
    #[test]
    fn a_text_of_assembly_can_define_a_name() {
        for text in [
            "memcpy:",
            "nop\nmemcpy: ret",
            "nop; memcpy: ret",
            "nop\rmemcpy:",
            "2: memcpy:",
            "memcpy :",
            "\"memcpy\":",
            "{0}:",
            "memcpy = 3",
            ".set memcpy, 3",
            ".globl memcpy",
            ".weak memcpy",
            ".comm memcpy, 8",
            ".macro a",
            ".include \"a.s\"",
            "/* a */ memcpy:",
            "/* a",
            "// /*\nmemcpy:\n// */",
            ".ascii \"/*\"\nmemcpy:\n.ascii \"*/\"",
        ] {
            assert!(defines(text), "{text}");
        }
        for text in [
            "",
            "nop",
            "2: dec {0}\njnz 2b",
            "lock cmpxchg [{x}], {y}",
            "/* {value} */",
            "// memcpy:",
            "# memcpy:",
            ".p2align 4",
            ".cfi_startproc",
            ".set noreorder",
            "mov {0}, qword ptr [rip + memcpy@GOTPCREL]",
        ] {
            assert!(!defines(text), "{text}");
        }
    }

    /// Where the text of an `asm!` comes from.
    #[test]
    fn the_text_of_an_asm_is_looked_for() {
        let cases = [
            ("fn f() { asm!(\"nop\", \"memcpy:\") }", true),
            (
                "fn f() { asm!(\"nop\", in(\"ax\") 3, options(att_syntax)) }",
                false,
            ),
            ("fn f() { asm!(\"/* {x} */\", x = in(reg) 3) }", false),
            ("fn f() { asm!(#[cfg(unix)] \"memcpy:\") }", true),
            ("fn f() { asm!(include_str!(\"a.s\")) }", true),
            ("fn f() { asm!(concat!(\"nop\", \"\\n\")) }", false),
            ("fn f() { asm!(concat!(\"memcpy\", \":\")) }", true),
            ("fn f() { asm!(stringify!(memcpy:)) }", true),
            (
                "macro_rules! div { () => { \"div {0}\" } } fn f() { asm!(div!(), in(reg) 3) }",
                false,
            ),
            (
                "macro_rules! div { () => { \"memcpy:\" } } fn f() { asm!(div!()) }",
                true,
            ),
            (
                "macro_rules! div { ($a:expr) => { $a } } fn f() { asm!(div!(\"memcpy:\")) }",
                true,
            ),
            (
                "macro_rules! div { () => { far() } } macro_rules! a { ($a:expr) => { asm!(div!($a)) } }",
                true,
            ),
            (
                "macro_rules! div { () => { other::text!() } } fn f() { asm!(div!()) }",
                true,
            ),
            ("fn f() { asm!(other::text!()) }", true),
            (
                "macro_rules! a { ($a:tt) => { asm!($a) } } fn f() { a!(\"memcpy:\") }",
                true,
            ),
            (
                "macro_rules! a { ($m:ident) => { $m!(\"memcpy:\") } } fn f() { a!(asm) }",
                true,
            ),
            (
                "macro_rules! a { ($m:ident) => { $m!(\"nop\") } } fn f() { a!(asm) }",
                false,
            ),
            (
                "use std::arch::asm as other; fn f() { other!(\"memcpy:\") }",
                true,
            ),
            (
                "use std::arch::{asm as other}; fn f() { other!(\"memcpy:\") }",
                true,
            ),
            (
                "use std::arch::global_asm as other; other!(\"memcpy:\");",
                true,
            ),
            (
                "mod asm { pub fn call() {} } use self::asm as choose; fn f() { m!(asm::call()) }",
                false,
            ),
            (
                "#[unsafe(naked)] fn f() { std::arch::naked_asm!(\"memcpy:\") }",
                true,
            ),
            (
                "#[unsafe(naked)] fn f() { std::arch::naked_asm!(\"ret\") }",
                false,
            ),
        ];
        for (library, is_there) in cases {
            let found = far("", &format!("--- far/src/lib.rs\n{library}\n"));
            assert_eq!(!found.is_empty(), is_there, "{library}: {found:?}");
        }
    }
}
