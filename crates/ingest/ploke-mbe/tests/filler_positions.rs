//! Does the way from `syn` back to our own tokens hold?
//!
//! Token `i` of a stream gets the span of character `i` of a filler text, so that `item.span().byte_range()` is a
//! range of token numbers. These tests use only `proc_macro2` and `syn`, not this crate. They show what the bridge
//! relies on, and fail if a new version of either changes it.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use proc_macro2::extra::invalidate_current_thread_spans;
use proc_macro2::{Delimiter, Group, Literal, Span, TokenStream, TokenTree};
use syn::parse::{ParseStream, Parser};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

/// Counts the bytes each thread holds, so that tests running beside each other do not disturb the count.
struct Counting;

thread_local! {
    static HELD: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

fn count(change: isize) {
    let _ = HELD.try_with(|held| {
        held.set(held.get() + change);
        let _ = PEAK.try_with(|peak| peak.set(peak.get().max(held.get())));
    });
}

// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size() as isize);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, place: *mut u8, layout: Layout) {
        count(-(layout.size() as isize));
        unsafe { System.dealloc(place, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// A filler of one number with as many digits as there are tokens. `Literal::subspan` gives the span of one digit.
struct Filler(Literal);

impl Filler {
    fn new(len: usize) -> Self {
        Self("1".repeat(len.max(1)).parse().expect("digits are a number"))
    }

    fn at(&self, index: usize) -> Span {
        self.0
            .subspan(index..index + 1)
            .expect("a digit for each token")
    }
}

/// Tokens of a stream, where each delimiter counts as one.
fn token_count(stream: TokenStream) -> usize {
    let count = |tree| match tree {
        TokenTree::Group(group) => 2 + token_count(group.stream()),
        _ => 1,
    };
    stream.into_iter().map(count).sum()
}

/// The same tokens, with token `next + i` at that character of the filler.
fn numbered(stream: TokenStream, filler: &Filler, next: &mut usize) -> TokenStream {
    let mut trees = Vec::new();
    for mut tree in stream {
        let first = *next;
        *next += 1;
        if let TokenTree::Group(group) = &tree {
            let inner = numbered(group.stream(), filler, next);
            let ends = filler.at(first).join(filler.at(*next));
            *next += 1;
            let mut group = Group::new(group.delimiter(), inner);
            group.set_span(ends.expect("both ends are in one filler"));
            tree = TokenTree::Group(group);
        } else {
            tree.set_span(filler.at(first));
        }
        trees.push(tree);
    }
    trees.into_iter().collect()
}

fn renumber(stream: TokenStream) -> TokenStream {
    let filler = Filler::new(token_count(stream.clone()));
    numbered(stream, &filler, &mut 0)
}

fn lex(text: &str) -> TokenStream {
    text.parse().expect("the text is tokens")
}

fn invisible(stream: TokenStream) -> TokenStream {
    TokenTree::Group(Group::new(Delimiter::None, stream)).into()
}

/// The bytes of each token, delimiters on their own, in the order of `numbered`.
fn token_bytes(stream: TokenStream, bytes: &mut Vec<Range<usize>>) {
    for tree in stream {
        match tree {
            TokenTree::Group(group) => {
                bytes.push(group.span_open().byte_range());
                token_bytes(group.stream(), bytes);
                bytes.push(group.span_close().byte_range());
            }
            leaf => bytes.push(leaf.span().byte_range()),
        }
    }
}

fn items(stream: TokenStream) -> Vec<syn::Item> {
    syn::parse2::<syn::File>(stream)
        .expect("the tokens are items")
        .items
}

fn ranges(stream: TokenStream) -> Vec<Range<usize>> {
    items(stream)
        .iter()
        .map(|item| item.span().byte_range())
        .collect()
}

/// Reads the ranges of everything that ploke or a matcher asks for, in the order of the tree.
#[derive(Default)]
struct Ranges(Vec<Range<usize>>);

macro_rules! record_ranges {
    ($($visit:ident: $node:ident),* $(,)?) => {
        impl<'ast> Visit<'ast> for Ranges {
            $(fn $visit(&mut self, node: &'ast syn::$node) {
                self.0.push(node.span().byte_range());
                visit::$visit(self, node);
            })*
        }
    };
}

record_ranges! {
    visit_item: Item,
    visit_impl_item: ImplItem,
    visit_trait_item: TraitItem,
    visit_foreign_item: ForeignItem,
    visit_attribute: Attribute,
    visit_field: Field,
    visit_variant: Variant,
    visit_signature: Signature,
    visit_generic_param: GenericParam,
    visit_type: Type,
    visit_path: Path,
    visit_lifetime: Lifetime,
    visit_block: Block,
    visit_stmt: Stmt,
    visit_pat: Pat,
    visit_expr: Expr,
}

fn ranges_of(file: &syn::File) -> Vec<Range<usize>> {
    let mut ranges = Ranges::default();
    ranges.visit_file(file);
    ranges.0
}

fn rust_files(folder: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).expect("the folder is there") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            rust_files(&path, files);
        } else if path.extension().is_some_and(|end| end == "rs") {
            files.push(path);
        }
    }
}

#[test]
fn items_mixed_from_macro_and_call() {
    // As a transcriber would join them: two texts, taken in turns.
    let call = lex("pub struct Named { field: u8 } fn body() { 1 }");
    let rules = lex("#[cfg(windows)] #[doc = \"x\"] const X: u8 = 1;");
    let call: Vec<TokenTree> = call.into_iter().collect();
    let rules: Vec<TokenTree> = rules.into_iter().collect();
    let mixed: TokenStream = rules[..2] // #[cfg(windows)]
        .iter()
        .chain(&call[..4]) // pub struct Named { .. }
        .chain(&rules[4..]) // const X: u8 = 1;
        .chain(&rules[2..4]) // #[doc = "x"]
        .chain(&call[4..]) // fn body() { 1 }
        .cloned()
        .collect();

    // `#[cfg(windows)]` is 7 tokens, `pub struct Named { field: u8 }` 8, the constant 7,
    // `#[doc = "x"]` 6 and the function 7.
    assert_eq!(ranges(renumber(mixed)), [0..15, 15..22, 22..35]);
}

#[test]
fn own_spans_of_two_texts_are_silently_wrong() {
    // The reason for the filler.
    let mixed: TokenStream = [lex("#[cfg(windows)]"), lex("struct A;")]
        .into_iter()
        .collect();
    let item = &items(mixed)[0];
    assert_eq!(item.span().byte_range(), 0..1);
}

#[test]
fn nested_groups_and_their_delimiters() {
    // mod a { impl B { fn c (  & self )  -> [  u8 ;  2  ]  {  (  [  1  ,  2  ]  )  }  }  }
    // 0   1 2 3    4 5 6  7 8  9 10   11 12 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29
    let stream = renumber(lex(
        "mod a { impl B { fn c(&self) -> [u8; 2] { ([1, 2]) } } }",
    ));
    let [syn::Item::Mod(module)] = &items(stream)[..] else {
        panic!("one module");
    };
    let (brace, content) = module.content.as_ref().expect("a body");
    assert_eq!(brace.span.open().byte_range(), 2..3);
    assert_eq!(brace.span.close().byte_range(), 29..30);
    let [syn::Item::Impl(block)] = &content[..] else {
        panic!("one impl");
    };
    assert_eq!(block.span().byte_range(), 3..29);
    assert_eq!(block.brace_token.span.open().byte_range(), 5..6);
    assert_eq!(block.brace_token.span.close().byte_range(), 28..29);
    let [syn::ImplItem::Fn(method)] = &block.items[..] else {
        panic!("one method");
    };
    assert_eq!(method.span().byte_range(), 6..28);
    assert_eq!(method.sig.paren_token.span.open().byte_range(), 8..9);
    assert_eq!(method.sig.paren_token.span.close().byte_range(), 11..12);
    assert_eq!(method.sig.output.span().byte_range(), 12..19);
    assert_eq!(method.block.span().byte_range(), 19..28);
}

#[test]
fn invisible_groups_keep_positions_and_meaning() {
    // const X : u8 = < 1 + 2 > * 2  ;  struct After ;     with < > for the invisible delimiters
    // 0     1 2 3  4 5 6 7 8 9 10 11 12 13    14    15
    let stream: TokenStream = [
        lex("const X: u8 ="),
        invisible(lex("1 + 2")),
        lex("* 2; struct After;"),
    ]
    .into_iter()
    .collect();
    let parsed = items(renumber(stream));
    let syn::Item::Const(constant) = &parsed[0] else {
        panic!("a constant");
    };
    assert_eq!(constant.span().byte_range(), 0..13);
    assert_eq!(parsed[1].span().byte_range(), 13..16);
    let syn::Expr::Binary(product) = &*constant.expr else {
        panic!("the group must keep the sum together");
    };
    assert!(matches!(product.op, syn::BinOp::Mul(_)));
    assert_eq!(product.left.span().byte_range(), 5..10);
    assert_eq!(product.span().byte_range(), 5..12);
}

#[test]
fn items_inside_invisible_groups() {
    // As a transcriber hands on `$vis`, `$item` and `$ty`, one `$vis` empty.
    let stream: TokenStream = [
        lex("#[cfg(unix)]"),                         // 0..7
        invisible(lex("pub fn a() {}")),             // 7..16
        invisible(TokenStream::new()),               // 16..18
        lex("struct B(u8);"),                        // 18..24
        invisible(lex("pub")),                       // 24..27
        lex("type C ="),                             // 27..30
        invisible(lex("Vec<u8>")),                   // 30..36
        lex(";"),                                    // 36..37
        invisible(invisible(lex("#[a] enum D {}"))), // 37..49
    ]
    .into_iter()
    .collect();
    // An item leaves out invisible delimiters at its ends: `a` ends before the closing one, `C` starts after the
    // opening one of its `pub`.
    assert_eq!(ranges(renumber(stream)), [0..15, 18..24, 25..37, 39..47]);
}

#[test]
fn a_parser_can_tell_where_it_stands() {
    // What the matcher needs: one stream for a whole call, forked for each rule, and the number of the next token.
    let stream = renumber(lex("a + b, Vec<u8> => { c d }"));
    let read = |input: ParseStream| {
        let at = |input: ParseStream| input.span().byte_range().start;
        let ahead = input.fork();
        ahead.parse::<syn::Expr>()?;
        assert_eq!(at(&ahead), 3);
        assert_eq!(at(input), 0, "a fork leaves the stream where it was");
        input.parse::<syn::Expr>()?;
        input.parse::<syn::Token![,]>()?;
        input.parse::<syn::Type>()?;
        assert_eq!(at(input), 8);
        input.parse::<syn::Token![=>]>()?;
        let inner;
        syn::braced!(inner in input);
        inner.parse::<syn::Ident>()?;
        inner.parse::<syn::Ident>()?;
        assert_eq!(at(&inner), 13, "at the end of a group, its closing one");
        assert!(input.is_empty());
        assert_eq!(at(input), 0, "at the very end `syn` has no position");
        Ok(())
    };
    read.parse2(stream).expect("the tokens parse");
}

/// Parses a text as it stands, and again with numbered tokens, and compares every node.
fn compare(text: &str) -> usize {
    let plain = syn::parse_file(text).expect("the file parses");
    assert!(plain.shebang.is_none());
    let stream = lex(text);
    let mut bytes = Vec::new();
    token_bytes(stream.clone(), &mut bytes);

    let expected = ranges_of(&plain);
    let found = ranges_of(&syn::parse2(renumber(stream)).expect("the tokens parse"));
    assert_eq!(expected.len(), found.len());
    for (expected, found) in expected.iter().zip(&found) {
        let found = match found.is_empty() {
            true => 0..0,
            false => bytes[found.start].start..bytes[found.end - 1].end,
        };
        assert_eq!(*expected, found);
    }
    found.len()
}

#[test]
fn every_node_of_real_files() {
    let ingest = Path::new(env!("CARGO_MANIFEST_DIR")).parent();
    let mut files = Vec::new();
    rust_files(
        &ingest
            .expect("a folder")
            .join("syn_parser/src/parser/visitor"),
        &mut files,
    );
    let mut nodes = 0;
    for file in files {
        nodes += compare(&std::fs::read_to_string(&file).expect("a file"));
        invalidate_current_thread_spans();
    }
    assert!(nodes > 30_000, "only {nodes} nodes were compared");
}

#[test]
fn many_expansions_on_one_thread_and_on_many() {
    let expand = |seed: usize| {
        let kept: Vec<(TokenStream, usize)> = (0..50)
            .map(|round| {
                let size = 1 + (seed * 7 + round * 13) % 40;
                let fields = "a: u8, ".repeat(size);
                let text = format!("struct S {{ {fields} }} fn f() {{}}");
                (renumber(lex(&text)), 4 + 4 * size)
            })
            .collect();
        // Read only when all of them are in the map, last first.
        for (stream, end) in kept.into_iter().rev() {
            assert_eq!(ranges(stream), [0..end, end..end + 6]);
        }
    };
    expand(0);
    std::thread::scope(|scope| {
        for seed in 1..=16 {
            scope.spawn(move || expand(seed));
        }
    });
}

#[test]
fn nothing_stays_after_clearing() {
    let text = "/// Text\npub struct Named { field: Vec<u8>, other: &'static str }\n".repeat(200);
    let round = || {
        let stream = renumber(lex(&text));
        assert_eq!(ranges(stream).len(), 200);
    };
    // The list of files keeps its capacity, so let it grow first.
    round();
    round();
    invalidate_current_thread_spans();
    let before = HELD.get();
    round();
    let kept = HELD.get() - before;
    assert!(kept > text.len() as isize, "only {kept} bytes without it");
    for _ in 0..20 {
        round();
        invalidate_current_thread_spans();
    }
    assert_eq!(HELD.get(), before, "one round keeps {kept} bytes");
    let first = lex("a").into_iter().next().expect("one token");
    assert_eq!(first.span().file(), "<parsed string 1>");
}

/// `cargo test --release -p ploke-mbe --test filler_positions -- --ignored --nocapture cost`
#[test]
#[ignore = "prints times; run it in a release build"]
fn cost() {
    println!(
        "tokens | lex text | filler: one number | filler: n tokens | number them | parse | item range | peak"
    );
    for fields in [10, 100, 1_000, 10_000, 100_000] {
        let text = format!("pub struct Named {{ {} }}", "a: Vec<u8>, ".repeat(fields));
        let runs = (200_000 / fields).clamp(3, 2_000) as u32;
        let mut times = [Duration::ZERO; 6];
        let mut tokens = 0;
        let mut peak = 0;
        for _ in 0..runs {
            invalidate_current_thread_spans();
            let held = HELD.get();
            PEAK.set(held);
            let mut last = Instant::now();
            let mut step = |slot: usize| {
                times[slot] += last.elapsed();
                last = Instant::now();
            };
            let stream = lex(&text);
            step(0);
            tokens = token_count(stream.clone());
            let filler = Filler::new(tokens);
            step(1);
            let stream = numbered(stream, &filler, &mut 0);
            step(3);
            let parsed = items(stream);
            step(4);
            assert_eq!(parsed[0].span().byte_range(), 0..tokens);
            step(5);
            peak = PEAK.get() - held;
            let puncts: Vec<Span> = lex(&";".repeat(tokens))
                .into_iter()
                .map(|tree| tree.span())
                .collect();
            step(2);
            drop(puncts);
        }
        let [lexed, number, puncts, numbered, parsed, range] = times.map(|time| time / runs);
        println!(
            "{tokens} | {lexed:?} | {number:?} | {puncts:?} | {numbered:?} | {parsed:?} | {range:?} | {} KB for {} KB of text",
            peak / 1024,
            text.len() / 1024
        );
    }
    invalidate_current_thread_spans();
}
