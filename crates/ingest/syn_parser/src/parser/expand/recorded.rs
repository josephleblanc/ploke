//! Derives of packages that are read from a record: what the item is that rustc gives them, and whether what they made can be
//! read at the end, when all names are known.
//!
//! The design is `docs/active/agents/2026-12-27_project-survey/design-recorded-macros.md`.

use std::cell::Cell;
use std::ops::Range;

use ploke_mbe::{BuiltinDerive, Context, DeriveInput, Edition, Token, TokenKind, Tokens};
use proc_macro2::{Span, TokenStream};
use quote::ToTokens as _;
use syn::punctuated::{Pair, Punctuated};
use syn::visit::Visit;

use super::names::Elsewhere;
use super::scope::Builds;
use super::{CallGap, Derives, ItemMark, MadeByDerive, Source, edition_of};
use crate::parser::macro_records::{CallerRecords, Recorded, RecordedKind};
use crate::parser::nodes::{DerivedBy, MacroCallNodeId};

/// An item with derives, as a procedural macro gets it, but that each `#[derive(..)]` is still there.
///
/// As `cfg_eval` of rustc_builtin_macros: on the item, `cfg` and `cfg_attr` are gone. Inside, what a `cfg` excludes is gone with
/// the comma after it, and a `cfg` that holds stays.
#[derive(Debug)]
pub(crate) struct ItemOfDerive {
    tokens: Tokens,
    /// Each derive by its number among the attributes of the item, with its tokens.
    derives: Vec<(usize, Range<usize>)>,
}

impl ItemOfDerive {
    /// `builds`: those that have the item. `in_builds`: those that have something with these attributes. `start`: where the text
    /// that was parsed starts in `source`.
    ///
    /// `None` if some part of it is only in some of its builds: then the macro makes different things in them, and the graph has
    /// one.
    pub(crate) fn read(
        input: DeriveInput,
        builds: Builds,
        in_builds: &dyn Fn(&[syn::Attribute]) -> Builds,
        source: &Source,
        start: usize,
    ) -> Option<Self> {
        let is_split = Cell::new(false);
        let is_active = |attributes: &[syn::Attribute]| {
            let own = builds.and(in_builds(attributes));
            is_split.set(is_split.get() || own.has_any() && !own.has_all_of(builds));
            own.has_any()
        };
        let token_at = |span: Span| {
            let bytes = span.byte_range();
            let place = bytes.start + start;
            match source {
                _ if bytes.is_empty() => None,
                Source::File(_) => Some(Token::written_at(place)),
                Source::Made(made) => made.tokens.token_at(place).copied(),
            }
        };
        let mut front = TokenStream::new();
        let (mut derives, mut count) = (Vec::new(), 0);
        for (number, attribute) in input.attributes().iter().enumerate() {
            if is_condition(attribute) || attribute.path().is_ident("cfg") {
                continue;
            }
            let length = Tokens::of_tree(attribute.to_token_stream(), &token_at).len();
            attribute.to_tokens(&mut front);
            if attribute.path().is_ident("derive") {
                derives.push((number, count..count + length));
            }
            count += length;
        }
        front.extend(without_attributes(input, &is_active));
        (!is_split.get()).then(|| Self {
            tokens: Tokens::of_tree(front, &token_at),
            derives,
        })
    }

    /// What the entries of this derive get: the item without it and without those before it.
    pub(super) fn for_derive(&self, attribute: usize) -> Tokens {
        let gone = self.derives.iter();
        let gone = gone.filter(|(number, _)| *number <= attribute);
        let gone: Vec<_> = gone.map(|(_, tokens)| tokens.clone()).collect();
        self.tokens.without(&gone)
    }
}

/// A `cfg_attr`. What it adds stands after it: see `visitor/cfg_attr.rs`.
fn is_condition(attribute: &syn::Attribute) -> bool {
    attribute.path().is_ident("cfg_attr")
}

/// The item without the attributes in front of it.
fn without_attributes(
    input: DeriveInput,
    is_active: &dyn Fn(&[syn::Attribute]) -> bool,
) -> TokenStream {
    let clean = |attributes: &mut Vec<syn::Attribute>| attributes.retain(|it| !is_condition(it));
    let clean_fields = |fields: &mut syn::Fields| match fields {
        syn::Fields::Named(syn::FieldsNamed { named: list, .. })
        | syn::Fields::Unnamed(syn::FieldsUnnamed { unnamed: list, .. }) => {
            keep(list, |field| is_active(&field.attrs));
            list.iter_mut().for_each(|field| clean(&mut field.attrs));
        }
        syn::Fields::Unit => {}
    };
    let clean_generics = |generics: &mut syn::Generics| {
        keep(&mut generics.params, |param| {
            is_active(attributes_of(param))
        });
        for param in &mut generics.params {
            match param {
                syn::GenericParam::Lifetime(param) => clean(&mut param.attrs),
                syn::GenericParam::Type(param) => clean(&mut param.attrs),
                syn::GenericParam::Const(param) => clean(&mut param.attrs),
            }
        }
    };
    match input {
        DeriveInput::Struct(item) => {
            let mut item = item.clone();
            item.attrs.clear();
            clean_generics(&mut item.generics);
            clean_fields(&mut item.fields);
            item.into_token_stream()
        }
        DeriveInput::Enum(item) => {
            let mut item = item.clone();
            item.attrs.clear();
            clean_generics(&mut item.generics);
            keep(&mut item.variants, |variant| is_active(&variant.attrs));
            for variant in &mut item.variants {
                clean(&mut variant.attrs);
                clean_fields(&mut variant.fields);
            }
            item.into_token_stream()
        }
        DeriveInput::Union(item) => {
            let mut item = item.clone();
            item.attrs.clear();
            clean_generics(&mut item.generics);
            keep(&mut item.fields.named, |field| is_active(&field.attrs));
            let fields = item.fields.named.iter_mut();
            fields.for_each(|field| clean(&mut field.attrs));
            item.into_token_stream()
        }
    }
}

fn attributes_of(param: &syn::GenericParam) -> &[syn::Attribute] {
    match param {
        syn::GenericParam::Lifetime(param) => &param.attrs,
        syn::GenericParam::Type(param) => &param.attrs,
        syn::GenericParam::Const(param) => &param.attrs,
    }
}

/// Each part goes with the comma after it.
fn keep<T, P>(list: &mut Punctuated<T, P>, is_kept: impl Fn(&T) -> bool) {
    let parts = std::mem::take(list).into_pairs();
    let (mut kept, mut last) = (Punctuated::new(), None);
    for part in parts {
        if !is_kept(part.value()) {
            continue;
        }
        match part {
            Pair::Punctuated(part, comma) => {
                kept.push_value(part);
                kept.push_punct(comma);
            }
            Pair::End(part) => last = Some(part),
        }
    }
    if let Some(last) = last {
        kept.push_value(last);
    }
    *list = kept;
}

/// What a derive made, from its record.
pub(super) struct FromRecord {
    tokens: Tokens,
    /// See [`MadeText::marks`](super::MadeText::marks).
    marks: Vec<ItemMark>,
    package: String,
}

impl FromRecord {
    /// For the derive with this number among those of an item. `None` if nothing is recorded for it.
    ///
    /// A record counts for one version of the package. If it is not known which one the build has, the record says it, if it has
    /// the macro of one alone.
    pub(super) fn find(
        records: &CallerRecords,
        meant: &Result<BuiltinDerive, Elsewhere>,
        derives: &Derives,
        number: usize,
        call: MacroCallNodeId,
        file: Edition,
    ) -> Option<Result<Self, CallGap>> {
        let Err(Elsewhere::Procedural {
            package,
            name,
            is_guess,
            helpers: _,
            is_compared: _,
        }) = meant
        else {
            return None;
        };
        let item = derives.recorded.as_ref()?;
        let item = item.for_derive(derives.attributes[number]);
        let (context, marks) = (derives.contexts[number], &derives.marks);
        let own = (context.0 as usize).checked_sub(1);
        let caller = own.map_or(file, |own| marks[own].edition);
        Some(
            match records.find(RecordedKind::Derive, package, name, &[&item]) {
                Recorded::Once { is_only: false, .. } if *is_guess => return None,
                Recorded::Once {
                    call: record,
                    edition,
                    is_only: _,
                } => {
                    let edition = edition_of(edition);
                    let mut marks = marks.clone();
                    marks.push(ItemMark { call, edition });
                    let own = u32::try_from(marks.len()).expect("the depth of calls is limited");
                    let tokens = record.answer(&[&item], context, Context(own));
                    let tokens = tokens.map_err(|fault| fault.to_string());
                    let tokens = tokens.and_then(|tokens| readable(tokens, edition, caller));
                    match tokens {
                        Ok(tokens) => Ok(Self {
                            tokens,
                            marks,
                            package: package.clone(),
                        }),
                        Err(why) => {
                            Err(CallGap::Derive(format!("its record cannot be read: {why}")))
                        }
                    }
                }
                Recorded::Differs => {
                    let why = format!("`{name}` of `{package}` made two things out of this item");
                    Err(CallGap::Derive(why))
                }
                Recorded::Nothing => return None,
            },
        )
    }

    pub(super) fn into_derive(self) -> MadeByDerive {
        MadeByDerive {
            tokens: self.tokens,
            marks: self.marks,
            by: DerivedBy::Recorded,
            paths: None,
            package: Some((self.package, false)),
        }
    }
}

/// What a derive made, if it can be read where it stands. `own` and `caller`: the editions of the macro and of who calls it.
fn readable(tokens: Tokens, own: Edition, caller: Edition) -> Result<Tokens, String> {
    // No place in the file has an impl of a derive.
    let tokens = tokens.without_origins();
    let file = syn::parse_file(tokens.text()).map_err(|error| error.to_string())?;
    if let Some(what) = comes_late(&file) {
        return Err(format!("it makes {what}, which is known too late"));
    }
    match read_by_edition(&tokens, own, caller) {
        Some(what) => Err(format!(
            "{what} can mean another thing in the edition of the macro"
        )),
        None => Ok(tokens),
    }
}

/// What can mean another thing in the edition of the macro, `own`, than in that of the caller.
///
/// For rustc a word is of the edition of the macro also if it is made with the call site. Here it has the context of the call,
/// so it is read by the edition of the caller. From 2021 on the editions differ in one thing that is looked at here:
/// `into_iter` of `Box<[T]>`. Before, also in closures, paths, panics and more.
fn read_by_edition(tokens: &Tokens, own: Edition, caller: Edition) -> Option<&'static str> {
    if own == caller {
        return None;
    }
    if own.min(caller) < Edition::E2021 {
        return Some("code");
    }
    has_word(tokens, "into_iter").then_some("`into_iter`")
}

fn has_word(tokens: &Tokens, word: &str) -> bool {
    (0..tokens.len()).any(|at| {
        let kind = tokens.get(at).map(|token| token.kind);
        kind == Some(TokenKind::Ident) && tokens.text_of(at) == word
    })
}

/// Something that gives a macro, a module or a name to others. Derives are read when all names are known, so nobody would have
/// looked there.
///
/// A macro or a module in a block is refused too: the walk through what a derive made, [`Expansion::walk_recorded`], has no files
/// and no macros of the text.
fn comes_late(file: &syn::File) -> Option<String> {
    let late = file.items.iter().find_map(|item| match item {
        syn::Item::Const(_)
        | syn::Item::Enum(_)
        | syn::Item::Fn(_)
        | syn::Item::Impl(_)
        | syn::Item::Static(_)
        | syn::Item::Struct(_)
        | syn::Item::Trait(_)
        | syn::Item::Type(_)
        | syn::Item::Union(_) => None,
        syn::Item::ExternCrate(_) => Some("an `extern crate`"),
        syn::Item::Macro(_) => Some("a macro or a call of one"),
        syn::Item::Mod(_) => Some("a module"),
        syn::Item::Use(_) => Some("a `use`"),
        // `syn` can get new kinds.
        _ => Some("an item that is not known"),
    });
    let late = late.map(str::to_string);
    late.or_else(|| comes_late_below(file))
}

/// The same for what a call in a block made: its names stay in the block.
pub(super) fn comes_late_in_block(made: &Tokens) -> Option<String> {
    match syn::parse_file(&format!("const _: () = {{ {} }};", made.text())) {
        Ok(file) => comes_late_below(&file),
        Err(_) => Some("something that is no code of a block".to_string()),
    }
}

fn comes_late_below(file: &syn::File) -> Option<String> {
    /// A macro in the place of an item of an impl or the like, and what is refused in a block.
    #[derive(Default)]
    struct Calls(Option<String>);

    impl Calls {
        fn note(&mut self, call: &syn::Macro) {
            let name = call.path.to_token_stream().to_string();
            self.0.get_or_insert(format!("the call `{name}!`"));
        }
    }

    impl Visit<'_> for Calls {
        fn visit_item_macro(&mut self, item: &syn::ItemMacro) {
            match &item.ident {
                Some(name) => {
                    self.0.get_or_insert(format!("the macro `{name}`"));
                }
                // That is a part of the code around it.
                None => {}
            }
        }

        fn visit_item_mod(&mut self, item: &syn::ItemMod) {
            self.0.get_or_insert(format!("the module `{}`", item.ident));
        }

        fn visit_item(&mut self, item: &syn::Item) {
            match item {
                syn::Item::Verbatim(_) => {
                    let what = "an item that is not known";
                    self.0.get_or_insert(what.to_string());
                }
                item => syn::visit::visit_item(self, item),
            }
        }

        fn visit_impl_item_macro(&mut self, item: &syn::ImplItemMacro) {
            self.note(&item.mac);
        }

        fn visit_trait_item_macro(&mut self, item: &syn::TraitItemMacro) {
            self.note(&item.mac);
        }

        fn visit_foreign_item_macro(&mut self, item: &syn::ForeignItemMacro) {
            self.note(&item.mac);
        }
    }

    let mut calls = Calls::default();
    calls.visit_file(file);
    calls.0
}

/// Whose word stands at this byte.
pub(crate) fn context_at(source: &Source, byte: usize) -> Context {
    match source {
        Source::File(_) => Context::ROOT,
        Source::Made(made) => made.tokens.context_at(byte),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str, own: Edition, caller: Edition) -> Result<(), String> {
        let tokens = Tokens::made(text).expect("tokens");
        readable(tokens, own, caller).map(|_| ())
    }

    #[test]
    fn what_others_could_name_comes_too_late() {
        let late = |text| read(text, Edition::E2024, Edition::E2024);
        for text in [
            "extern crate a;",
            "use a::b;",
            "mod a {}",
            "macro_rules! a { () => {} }",
            "a!();",
            "const _: () = { mod a {} };",
            "const _: () = { macro_rules! a { () => {} } };",
            "fn f() { mod a; }",
            "impl A { a!(); }",
            "trait A { a!(); }",
            "extern \"C\" { a!(); }",
            "fn f() { impl A { a!(); } }",
        ] {
            let why = late(text).expect_err(text);
            // `syn` reads an `extern` block as an item of its own.
            assert!(why.contains("known too late"), "{text}: {why}");
        }
        for text in [
            "const _: () = { extern crate a as b; use b::c; a!(); impl b::D for E {} };",
            "struct A; enum B {} union C { a: u8 } trait D {} type E = u8; static F: u8 = 1;",
            "impl A { fn f() { a!(); } }",
        ] {
            assert_eq!(late(text), Ok(()), "{text}");
        }
    }

    #[test]
    fn a_word_is_read_only_if_both_editions_agree_on_it() {
        use Edition::{E2015, E2018, E2021, E2024};
        let (plain, iterates) = ("fn f() { a() }", "fn f() { a.into_iter() }");
        for edition in [E2015, E2018, E2021, E2024] {
            assert_eq!(read(iterates, edition, edition), Ok(()));
        }
        for (own, caller) in [(E2021, E2024), (E2024, E2021)] {
            assert_eq!(read(plain, own, caller), Ok(()));
            assert!(read(iterates, own, caller).is_err());
        }
        for (own, caller) in [(E2015, E2018), (E2018, E2021), (E2024, E2018)] {
            assert!(read(plain, own, caller).is_err());
        }
    }
}
