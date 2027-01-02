//! Records of procedural macros, as the recorder writes them: which call one answers, and what stands in its place then.

use ploke_mbe::{
    Context, Edition, PackageIndex, RecordFault, RecordedCall, Rules, Token, TokenKind, Tokens,
    key_of,
};
use quote::ToTokens as _;

const CALL: Context = Context(7);
const MACRO: Context = Context(8);

fn lexed(text: &str) -> Tokens {
    Tokens::lex(text, 0..text.len()).expect("tokens")
}

/// `;` ends a line here.
fn read(lines: &str) -> RecordedCall {
    let call = RecordedCall::read(lines.split("; "));
    call.expect("as the recorder writes it")
}

fn answer(record: &str, input: &Tokens) -> Result<Tokens, RecordFault> {
    let record = read(record);
    assert_eq!(
        record.key(),
        key_of(&[input]),
        "the record is of this input"
    );
    record.answer(&[input], CALL, MACRO)
}

/// Each token with its place in the input and its context.
fn words(tokens: &Tokens) -> Vec<(String, Option<usize>, u32)> {
    let places = tokens.starts().map(|(_, origin)| origin.written());
    let words = places.enumerate().map(|(at, place)| {
        let word = tokens.text_of(at).to_string();
        let start = tokens.bytes(at..at + 1).start;
        (word, place, tokens.context_at(start).0)
    });
    words.collect()
}

#[test]
fn each_word_of_an_answer_says_whose_it_is() {
    let made = answer(
        "IN; i struct; i S; OUT; =1 i S; ~1 i New; c i here; m i own; =1 i Other",
        &lexed("struct  S"),
    );
    let expected = [
        ("S", Some(8), 0),
        ("New", None, 0),
        ("here", None, CALL.0),
        ("own", None, MACRO.0),
        // The macro gave another word the place of `S`.
        ("Other", None, 0),
    ];
    let expected = expected.map(|(word, place, context)| (word.to_string(), place, context));
    assert_eq!(words(&made.expect("an answer")), expected);
}

#[test]
fn lifetimes_signs_and_comments_come_back_as_one_word() {
    let input = lexed("/// a \"b\"\n'a");
    let made = answer(
        "IN; p #; [; i doc; p =; l \" a \\\\\"b\\\\\"\"; ]; j '; i a; \
         OUT; =6 j '; =7 i a; c j :; c p :; c i x; =0 p #; =1 [; =2 i doc; =3 p =; =4 l \" a \\\\\"b\\\\\"\"; =5 ]",
        &input,
    );
    let made = made.expect("an answer");
    assert_eq!(made.text(), "'a :: x # [doc = \" a \\\"b\\\"\"]");
    assert_eq!(words(&made)[0], ("'a".to_string(), Some(10), 0));
}

#[test]
fn a_record_has_the_key_of_its_input_alone() {
    let record = read("IN; i a; j +; p =; l 1; OUT").key();
    // `proc_macro2` and rustc do not agree on what is joint.
    assert_eq!(record, key_of(&[&lexed("a + = 1")]));
    for other in ["a += 2", "b += 1", "a -= 1", "a += 1 1", "a +=", "(a += 1)"] {
        assert_ne!(record, key_of(&[&lexed(other)]), "{other}");
    }
    let [one, two] = [lexed("a"), lexed("b")];
    assert_ne!(key_of(&[&one, &two]), key_of(&[&lexed("a b")]));
    // Only the text of a comment counts by its value: a macro can tell `r"x"` from `"x"`.
    assert_ne!(key_of(&[&lexed("\"x\"")]), key_of(&[&lexed("r\"x\"")]));
}

#[test]
fn what_cannot_be_read_surely_is_no_answer() {
    let input = lexed("a");
    let fault = |record: &str| answer(record, &input).expect_err("no answer");
    let group = |word: &str| RecordFault::Group(word.to_string());
    assert_eq!(fault("IN; i a; PANIC"), RecordFault::Panicked);
    let unknown = RecordFault::Unknown("x".to_string());
    assert_eq!(fault("IN; i a; OUT; ? i x"), unknown);
    assert_eq!(fault("IN; i a; OUT; c i $crate"), RecordFault::Crate);
    // `1 + 2` in a group, times 3: rustc's parser takes the group away, or not, by who made it.
    let sum = "IN; i a; OUT; c <; c l 1; c p +; c l 2; c >; c p *; c l 3";
    assert_eq!(fault(sum), group("+"));
    let made = answer(
        "IN; i a; OUT; c <; c i Vec; c p <; c i T; c p >; c >; c p *",
        &input,
    );
    assert_eq!(made.expect("a path").text(), "Vec < T > *");
}

#[test]
fn a_file_that_no_recorder_wrote_is_refused() {
    for lines in [
        "i a",
        "IN; x a",
        "IN; i a; OUT; i a",
        "IN; i a; OUT; =1 i a",
        "IN; (; OUT",
        "IN; (; ]; OUT",
        "IN; OUT; OUT",
        "IN; PANIC; i a",
        "IN; l a\\b; OUT",
    ] {
        let read = RecordedCall::read(lines.split("; "));
        assert!(read.is_err(), "{lines}");
    }
}

/// The package that `$crate` means is in no record, so it has to come from the input.
#[test]
fn a_crate_word_keeps_its_package() {
    let rules = Rules::new(lexed("() => { $crate::S }"), Edition::E2021).expect("a definition");
    let input = rules.expand(&lexed(""), PackageIndex(3)).expect("a result");
    let made = answer(
        "IN; i $crate; j :; p :; i S; OUT; c i x; =0 i $crate; =1 j :; =2 p :; =3 i S",
        &input,
    );
    let made = made.expect("an answer");
    let at = made.text().find("crate").expect("the word");
    assert_eq!(made.crate_at(at), Some(PackageIndex(3)));
}

/// What `syn` has read and cut is the same as the text without that part.
#[test]
fn the_tokens_of_a_tree_are_those_of_its_text() {
    let text = "#[a] struct S<'a> { /// x\n b: &'a [u8; 1], c: m!(1 <<= 2), }";
    let whole = lexed(text);
    let item: syn::ItemStruct = syn::parse_str(text).expect("an item");
    let token_at = |span: proc_macro2::Span| Some(Token::written_at(span.byte_range().start));
    let tree = Tokens::of_tree(item.to_token_stream(), &token_at);
    assert_eq!(key_of(&[&tree]), key_of(&[&whole]));
    let places = |tokens: &Tokens| {
        let places = tokens.starts().map(|(_, origin)| origin.written());
        places.collect::<Vec<_>>()
    };
    assert_eq!(places(&tree), places(&whole));
    let cut = tree.without(&[0..4]);
    assert_eq!(key_of(&[&cut]), key_of(&[&lexed(&text[5..])]));
    assert_eq!(cut.text_of(0), "struct");
    let is_open = |at| {
        matches!(
            cut.get(at).map(|token| token.kind),
            Some(TokenKind::Open(_))
        )
    };
    assert!(is_open(5));
}
