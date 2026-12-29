//! The derives in `rustc/derives.rs` and `rustc/derives_rejected.rs`, and what rustc makes of them, which
//! `rustc/make.sh` has saved. Impls are compared token by token, without the bodies of methods.

use std::collections::{BTreeMap, HashMap};

use ploke_mbe::{
    BuiltinDerive, CrateName, DeclarativeMacro, DeriveError, DeriveFault, DeriveItem,
    DeriveOutcome, DerivePath, Derived, Edition, FragmentKind, InCall, NotInCall, Piece, Token,
    parse_tokens, part_tokens, token_range,
};
use quote::ToTokens;

fn read(name: &str) -> String {
    let path = format!("{}/tests/rustc/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn core() -> CrateName {
    CrateName::foreign("core").expect("an identifier")
}

/// The conditions of the test files.
fn holds(condition: &str) -> Result<bool, String> {
    match condition {
        "all()" | "not(any())" => Ok(true),
        "any()" => Ok(false),
        other => Err(format!("`{other}` is unknown")),
    }
}

/// Every path here means the derive of `std`.
fn of_std(path: &DerivePath) -> Option<BuiltinDerive> {
    let text = path.to_string();
    BuiltinDerive::from_name(text.rsplit("::").next()?)
}

fn item(tokens: &[Token]) -> DeriveItem {
    let item = DeriveItem::read(tokens, holds).expect("an item");
    item.expect("no `cfg` excludes it")
}

fn lexed(text: &str) -> Piece {
    Piece::lex(text, 0).expect("tokens")
}

/// The text of an impl without the bodies of its methods.
fn impl_text(mut item: syn::ItemImpl) -> String {
    for part in &mut item.items {
        if let syn::ImplItem::Fn(method) = part {
            method.block.stmts.clear();
        }
    }
    let text = item.to_token_stream().to_string();
    // rustc writes the root as `::core`, and does not repeat `r#` where a name needs none.
    text.replace(":: core ::", "core ::").replace("r#", "")
}

/// The texts of the impls for each type, sorted, since rustc puts those of a later attribute first.
type Impls = BTreeMap<String, Vec<String>>;

fn add(impls: &mut Impls, item: syn::ItemImpl) {
    let syn::Type::Path(on) = &*item.self_ty else {
        panic!("a derive is on a named type");
    };
    let name = on.path.segments[0].ident.to_string();
    let texts = impls.entry(name).or_default();
    texts.push(impl_text(item));
    texts.sort();
}

/// The items in the body of a function.
fn inner_items(function: &syn::ItemFn) -> Vec<syn::Item> {
    let items = function.block.stmts.iter().filter_map(|it| match it {
        syn::Stmt::Item(item) => Some(item.clone()),
        _ => None,
    });
    items.collect()
}

/// The impls that rustc has made, of these items and those in modules and functions.
fn saved_impls(items: Vec<syn::Item>, impls: &mut Impls) {
    for item in items {
        match item {
            syn::Item::Impl(item) => {
                let is_derived = |it: &syn::Attribute| it.path().is_ident("automatically_derived");
                if item.attrs.iter().any(is_derived) {
                    add(impls, item);
                }
            }
            syn::Item::Mod(item) => saved_impls(item.content.expect("a body").1, impls),
            syn::Item::Fn(item) => saved_impls(inner_items(&item), impls),
            _ => {}
        }
    }
}

/// A part of a file or of an expansion. A call or a definition has its name and what is inside.
enum Part {
    Type(Vec<Token>),
    Rules(String, Vec<Token>),
    Call(String, Vec<Token>),
}

fn collect(items: &[syn::Item], tokens: &[Token], found: &mut Vec<Part>) {
    for item in items {
        match item {
            syn::Item::Struct(_) | syn::Item::Enum(_) | syn::Item::Union(_) => {
                let range = token_range(item).expect("a place");
                found.push(Part::Type(tokens[range].to_vec()));
            }
            syn::Item::Macro(item) => {
                let inside = token_range(&item.mac.tokens).expect("a place");
                let inside = tokens[inside].to_vec();
                found.push(match &item.ident {
                    Some(name) => Part::Rules(name.to_string(), inside),
                    None => Part::Call(item.mac.path.segments[0].ident.to_string(), inside),
                });
            }
            syn::Item::Mod(item) => {
                collect(&item.content.as_ref().expect("a body").1, tokens, found);
            }
            syn::Item::Fn(item) => collect(&inner_items(item), tokens, found),
            _ => {}
        }
    }
}

/// All types that the tokens have or make, each with its attributes.
fn types(tokens: &[Token], macros: &mut HashMap<String, DeclarativeMacro>) -> Vec<Vec<Token>> {
    let parts = parse_tokens(tokens, |input| {
        let mut found = Vec::new();
        collect(&input.parse::<syn::File>()?.items, tokens, &mut found);
        Ok(found)
    });
    let mut found = Vec::new();
    for part in parts.expect("items") {
        match part {
            Part::Type(tokens) => found.push(tokens),
            Part::Rules(name, rules) => {
                let home = CrateName::home();
                let read = DeclarativeMacro::read(&name, &rules, Edition::E2024, &home);
                macros.insert(name, read.expect("rules"));
            }
            Part::Call(name, call) => {
                let expansion = macros[&name].expand(&call, Default::default());
                found.extend(types(expansion.expect("a match").tokens(), macros));
            }
        }
    }
    found
}

fn made(derived: Derived) -> Vec<ploke_mbe::DerivedImpl> {
    match derived.outcome {
        DeriveOutcome::Made(impls) => impls,
        other => panic!("{}: {other:?}", derived.path),
    }
}

#[test]
fn impls_are_those_of_rustc() {
    let piece = Piece::lex_file(&read("derives.rs")).expect("tokens");
    let mut impls = Impls::new();
    for tokens in types(piece.tokens(), &mut HashMap::new()) {
        let derived = item(&tokens).expand(&core(), of_std);
        for one in derived.into_iter().flat_map(made) {
            let read = parse_tokens(one.tokens(), |input| {
                let mut found = Impls::new();
                add(&mut found, input.parse()?);
                Ok(found)
            });
            for (name, texts) in read.expect("an impl") {
                let all = impls.entry(name).or_default();
                all.extend(texts);
                all.sort();
            }
        }
    }

    let text = read("derives.txt");
    let expanded = text.splitn(3, '\n').nth(2).expect("after two lines");
    let mut saved = Impls::new();
    saved_impls(syn::parse_file(expanded).expect("Rust").items, &mut saved);

    for (name, saved) in &saved {
        assert_eq!(impls.get(name), Some(saved), "{name}");
    }
    assert_eq!(impls.len(), saved.len(), "types with impls");
    let count: usize = saved.values().map(Vec::len).sum();
    assert_eq!((saved.len(), count), (55, 198), "none was lost on the way");
}

/// What rustc says in place of this fault.
fn message(fault: &DeriveFault) -> &'static str {
    match fault {
        DeriveFault::NotAType => "`derive` may only be applied to",
        DeriveFault::NoList => "malformed `derive` attribute",
        DeriveFault::NoPath => "expected path to a trait, found literal",
        DeriveFault::Arguments => "traits in `#[derive(...)]` don't accept",
        DeriveFault::Union => "this trait cannot be derived for unions",
        DeriveFault::PackedEnum => "the `repr(packed)` attribute cannot be used on enums",
        DeriveFault::MacroInField => "`derive` cannot be used on items with type macros",
        DeriveFault::NoDefault => "`#[derive(Default)]` on enum with no `#[default]`",
        DeriveFault::TwoDefaults => "multiple declared defaults",
        DeriveFault::DefaultFields | DeriveFault::DefaultPlace => {
            "the `#[default]` attribute may only be used on unit enum variants"
        }
        DeriveFault::DefaultOpen => "default variant must be exhaustive",
        DeriveFault::DefaultRepeated => "multiple `#[default]` attributes",
        DeriveFault::DefaultArguments => "`#[default]` attribute does not accept a value",
        other => panic!("not one of rustc's: {other}"),
    }
}

/// What is refused, and how many derives make an impl.
fn refusals(tokens: &[Token]) -> (Vec<DeriveError>, usize) {
    let item = match DeriveItem::read(tokens, holds) {
        Ok(item) => item.expect("no `cfg` excludes it"),
        Err(error) => return (vec![error], 0),
    };
    let mut refused = Vec::new();
    let mut count = 0;
    for derived in item.expand(&core(), of_std) {
        match derived.outcome {
            DeriveOutcome::Refused(error) => refused.push(error),
            DeriveOutcome::Made(_) => count += 1,
            DeriveOutcome::NotBuiltIn => panic!("{} is not built in", derived.path),
        }
    }
    (refused, count)
}

#[test]
fn what_rustc_refuses_is_refused_at_the_same_line() {
    let text = read("derives_rejected.rs");
    let piece = Piece::lex_file(&text).expect("tokens");
    let items = parse_tokens(piece.tokens(), |input| {
        let items = input.parse::<syn::File>()?.items;
        let has_derive = |item: &&syn::Item| {
            let text = item.to_token_stream().to_string();
            text.contains("[derive")
        };
        let ranges = items.iter().filter(has_derive).map(token_range);
        Ok(ranges.map(|it| it.expect("a place")).collect::<Vec<_>>())
    });
    let mut refused = BTreeMap::new();
    let mut accepted = 0;
    for range in items.expect("items") {
        let (errors, count) = refusals(&piece.tokens()[range]);
        accepted += count;
        for error in errors {
            let at = error.at.expect("a place").origin().expect("written");
            let start = piece.bytes(at).expect("in this file").start;
            let line = text[..start].matches('\n').count() + 1;
            refused.insert(line, error.fault);
        }
    }
    // `derives_rejected.rs:13:1: error[E0774]: message`
    let saved = read("derives_rejected.txt");
    let mut count = 0;
    for error in saved.lines() {
        let Some(error) = error.strip_prefix("derives_rejected.rs:") else {
            continue;
        };
        let line: usize = error.split(':').next().unwrap().parse().expect("a line");
        let fault = refused.get(&line).unwrap_or_else(|| panic!("{error}"));
        assert!(error.contains(message(fault)), "{fault:?}, but {error}");
        count += 1;
    }
    assert_eq!((refused.len(), accepted), (count, 1), "{refused:#?}");
}

#[test]
fn derives_of_packages_are_named_and_not_expanded() {
    let piece = lexed("#[derive(Clone, Serialize)] #[derive(thiserror::Error)] struct S;");
    let derived = item(piece.tokens()).expand(&core(), of_std);
    let outcomes = derived
        .iter()
        .map(|it| (it.path.to_string(), it.outcome == DeriveOutcome::NotBuiltIn));
    let expected = [
        ("Clone", false),
        ("Serialize", true),
        ("thiserror::Error", true),
    ];
    let expected = expected.map(|(path, is_other)| (path.to_owned(), is_other));
    assert_eq!(outcomes.collect::<Vec<_>>(), expected);
}

/// `use derive_more::Copy` makes the name mean another macro, which only the caller can know.
#[test]
fn the_caller_decides_what_a_name_means() {
    let piece = lexed("#[derive(Copy, Clone)] struct S;");
    let mut derived = item(piece.tokens()).expand(&core(), |path| {
        of_std(path).filter(|found| *found == BuiltinDerive::Clone)
    });
    let clone = derived.pop().expect("two entries");
    // Another package's `Copy` does not count, so there is no `TrivialClone`.
    assert_eq!(made(clone).len(), 1);
    let copy = derived.pop().expect("two entries");
    assert_eq!(copy.outcome, DeriveOutcome::NotBuiltIn);
}

#[test]
fn only_what_the_compiler_keeps_for_itself_is_internal() {
    let piece = lexed("#[derive(Clone, PartialEq, Copy, Eq)] struct S;");
    let derived = item(piece.tokens()).expand(&core(), of_std).into_iter();
    let internal = derived.map(|it| made(it).iter().map(|it| it.is_internal()).collect());
    let expected = [
        vec![true, false],
        vec![true, false],
        vec![false],
        vec![false],
    ];
    assert_eq!(internal.collect::<Vec<Vec<_>>>(), expected);
}

#[test]
fn an_impl_is_never_text_of_the_file() {
    let piece = Piece::lex_file(&read("derives.rs")).expect("tokens");
    let mut written = 0;
    for tokens in types(piece.tokens(), &mut HashMap::new()) {
        let derived = item(&tokens).expand(&core(), of_std);
        for one in derived.into_iter().flat_map(made) {
            let found = InCall::find(one.tokens(), &piece);
            assert!(matches!(found, Err(NotInCall::Foreign { .. })), "{found:?}");
            let has_place = |token: &&Token| token.origin().is_some();
            written += one.tokens().iter().filter(has_place).count();
        }
    }
    assert!(written > 500, "{written} copied tokens know their place");
}

#[test]
fn a_false_condition_removes_the_item() {
    let piece = lexed("#[derive(Clone)] #[cfg(any())] struct S;");
    assert_eq!(DeriveItem::read(piece.tokens(), holds), Ok(None));
}

/// rustc accepts these, so nothing may be left out in silence.
#[test]
fn what_is_not_supported_is_an_error() {
    let fault = |text: &str| {
        let error = refusals(lexed(text).tokens()).0.pop().expect("an error");
        let at = error.at.expect("a place");
        (error.fault, at.kind().expect("no group").to_string())
    };
    assert_eq!(
        fault("#[derive_const(Clone)] struct S;"),
        (DeriveFault::Const, "Clone".to_owned())
    );
    assert_eq!(
        fault("#[derive(Clone)] struct S<T>(T, [u8; { #[cfg(any())] {} 1 }]);"),
        (DeriveFault::ConditionInField, "#".to_owned())
    );
    let message = "`unix` is unknown".to_owned();
    assert_eq!(
        fault("#[derive(Clone)] struct S(#[cfg(unix)] u8);"),
        (DeriveFault::Condition { message }, "cfg".to_owned())
    );
    let (error, at) = fault("#[derive(Clone)] struct S { a: u8 = 1 }");
    assert!(matches!(error, DeriveFault::Syntax { .. }), "{error}");
    assert_eq!(at, "=");
}

#[test]
fn a_result_can_leave_its_thread() {
    fn is_send<T: Send + Sync + 'static>() {}
    is_send::<DeriveItem>();
    is_send::<Derived>();
}

/// As in `$v struct S;` with `$v:vis`, where the range of the item has only the end of the group.
#[test]
fn a_part_comes_with_both_ends_of_a_group() {
    let group = |kind, inside: &[Token]| Token::fragment(kind, inside);
    let (public, rest) = (lexed("pub"), lexed("struct S<T: Copy>;"));
    let [before, bound, after] = [0..5, 5..6, 6..8].map(|range| &rest.tokens()[range]);
    let empty = group(FragmentKind::Vis, &[]);
    let deeper = [&empty[..], public.tokens()].concat();
    let inner = group(FragmentKind::Path, bound);
    for vis in [public.tokens(), &deeper] {
        let vis = group(FragmentKind::Vis, vis);
        let tokens = [&vis[..], before, &inner, after].concat();
        let read = parse_tokens(&tokens, |input| {
            let item: syn::ItemStruct = input.parse()?;
            let param = item.generics.params.first().expect("one");
            let parts = [part_tokens(&item, &tokens), part_tokens(param, &tokens)];
            Ok(parts.map(|part| part.expect("a place").to_vec()))
        });
        let [item, param] = read.expect("a struct");
        assert_eq!(item, tokens);
        assert_eq!(param, [&before[3..], &inner].concat());
    }
}
