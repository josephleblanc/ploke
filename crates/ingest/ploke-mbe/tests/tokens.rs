//! Tokens from text: what they are, and that each one knows its bytes.

use std::path::{Path, PathBuf};

use ploke_mbe::{DeclarativeMacro, InCall, LexError, Piece, Token, TokenKind};

/// Each token with its text in the file.
fn written<'t>(piece: &Piece, file: &'t str) -> Vec<(String, &'t str)> {
    let one = |token: &Token| {
        let bytes = token.origin().and_then(|origin| piece.bytes(origin));
        let kind = token.kind().expect("a visible token");
        (kind.to_string(), &file[bytes.expect("a place in the file")])
    };
    piece.tokens().iter().map(one).collect()
}

/// Checks each token against the file, and that only space and comments are between them.
fn check(file: &str) -> usize {
    let piece = Piece::lex_file(file).expect("the file is tokens");
    let mut comment_end = 0;
    let mut last = file.find(|char| char != '\u{feff}').unwrap_or(0);
    if file[last..].starts_with("#!") && !file[last..].starts_with("#![") {
        last = file.find('\n').expect("more than a shebang");
    }
    for token in piece.tokens() {
        let origin = token.origin().expect("a written token");
        let bytes = piece.bytes(origin).expect("from this piece");
        let text = &file[bytes.clone()];
        if bytes.end == comment_end {
            continue; // the rest of `#[doc = ".."]`
        }
        assert!(bytes.start >= last && !text.is_empty());
        let between = file[last..bytes.start].trim_start();
        assert!(
            between.is_empty() || between.starts_with("//") || between.starts_with("/*"),
            "lost: {between}"
        );
        if ["///", "//!", "/**", "/*!"]
            .iter()
            .any(|start| text.starts_with(start))
        {
            comment_end = bytes.end;
        } else {
            assert_eq!(token.kind().expect("a visible token").to_string(), text);
        }
        last = bytes.end;
    }
    piece.tokens().len()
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
fn literals_names_and_lifetimes_are_as_written() {
    // One token each.
    for text in [
        "r\"a\\\"",
        "r##\"a \"# b\"##",
        "b\"a\\x00\"",
        "br#\"a\"b\"#",
        "c\"a\"",
        "cr#\"a\"b\"#",
        "\"ä \\u{1F600} 😀\"",
        "\"two \\\n   lines\"",
        "'ä'",
        "'\\''",
        "b'\\n'",
        "1.",
        "1.0e-3_f64",
        "0xFFu8",
        "1_000usize",
        "r#type",
        "größe",
        "_",
        "'a",
        "'static",
        "'_",
        "'r#a",
    ] {
        let file = format!("/* ä */ {text} /* 😀 */");
        let piece = Piece::lex(&file, 0).expect("one token");
        assert_eq!(written(&piece, &file), [(text.to_owned(), text)]);
    }
}

#[test]
fn kinds_of_tokens() {
    let piece = Piece::lex("r#in 'a 'b' ()", 0).expect("tokens");
    let kinds: Vec<_> = piece.tokens().iter().filter_map(Token::kind).collect();
    use ploke_mbe::Bracket::Round;
    assert_eq!(
        kinds,
        [
            &TokenKind::Ident("r#in".into()),
            &TokenKind::Lifetime("'a".into()),
            &TokenKind::Literal("'b'".into()),
            &TokenKind::Open(Round),
            &TokenKind::Close(Round),
        ]
    );
}

#[test]
fn dots_and_numbers_split_as_in_rustc() {
    let texts = |file: &str| -> Vec<String> {
        let piece = Piece::lex(file, 0).expect("tokens");
        let texts = written(&piece, file);
        texts.into_iter().map(|(_, text)| text.to_owned()).collect()
    };
    assert_eq!(texts("1.0.0"), ["1.0", ".", "0"]);
    assert_eq!(texts("1."), ["1."]);
    assert_eq!(texts("1.."), ["1", ".", "."]);
    assert_eq!(texts("1.max"), ["1", ".", "max"]);
    assert_eq!(texts("x.0.1"), ["x", ".", "0.1"]);
    assert_eq!(texts("-1.5"), ["-", "1.5"]);
}

#[test]
fn a_doc_comment_is_an_attribute_with_the_bytes_of_the_comment() {
    let file = "x /// ä \"b\"\ny\n/*! c */ #[doc = \"d\"]";
    let piece = Piece::lex(file, 0).expect("tokens");
    let outer = "/// ä \"b\"";
    let inner = "/*! c */";
    let expected = [
        ("x", "x"),
        ("#", outer),
        ("[", outer),
        ("doc", outer),
        ("=", outer),
        ("r#\" ä \"b\"\"#", outer),
        ("]", outer),
        ("y", "y"),
        ("#", inner),
        ("!", inner),
        ("[", inner),
        ("doc", inner),
        ("=", inner),
        ("r\" c \"", inner),
        ("]", inner),
        ("#", "#"),
        ("[", "["),
        ("doc", "doc"),
        ("=", "="),
        ("\"d\"", "\"d\""),
        ("]", "]"),
    ];
    let found = written(&piece, file);
    let found: Vec<_> = found.iter().map(|(kind, text)| (&**kind, *text)).collect();
    assert_eq!(found, expected);
}

#[test]
fn a_part_of_a_file_has_places_in_the_file() {
    let file = "// größe\nm! { a => 'b' }";
    let start = file.find('{').expect("a call") + 1;
    let piece = Piece::lex(&file[start..file.len() - 1], start).expect("tokens");
    let texts: Vec<_> = written(&piece, file)
        .into_iter()
        .map(|(_, text)| text)
        .collect();
    assert_eq!(texts, ["a", "=", ">", "'b'"]);
}

#[test]
fn another_piece_does_not_answer_for_a_token() {
    let one = Piece::lex("a", 0).expect("tokens");
    let two = Piece::lex("a", 0).expect("tokens");
    let origin = one.tokens()[0].origin().expect("a written token");
    assert_eq!(one.bytes(origin), Some(0..1));
    assert_eq!(two.bytes(origin), None);
}

#[test]
fn a_first_line_that_is_no_attribute_is_left_out() {
    let first = |file: &str| {
        let piece = Piece::lex_file(file).expect("tokens");
        let origin = piece.tokens()[0].origin().expect("a written token");
        piece.bytes(origin).expect("from this piece").start
    };
    assert_eq!(first("#!/usr/bin/env it's\nfn a() {}"), 20);
    assert_eq!(first("\u{feff}#!/bin/x\nfn a() {}"), 12);
    assert_eq!(first("#!//usr/bin/env\nfn a() {}"), 16);
    assert_eq!(first("#![allow(x)]"), 0);
    assert_eq!(first("\u{feff}#! [allow(x)]"), 3);
    assert_eq!(first("#!/* [ /* */ */ // \n////\n [allow(x)]"), 0);
    assert_eq!(first("#!/** doc */\n[a]"), 13);
}

#[test]
fn a_fault_in_the_text_has_its_place_in_the_file() {
    let at = |text| Piece::lex(text, 100).expect_err("no tokens");
    assert_eq!(at("ä \"b"), LexError::NoToken { at: 103 });
    assert_eq!(at("ä ( ]"), LexError::NoToken { at: 105 });
    assert_eq!(at("ä ( a"), LexError::NoToken { at: 103 });
}

#[test]
fn deep_nesting_does_not_overflow() {
    let deep = 100_000;
    let file = "(".repeat(deep) + &")".repeat(deep);
    let piece = Piece::lex(&file, 0).expect("tokens");
    assert_eq!(piece.tokens().len(), 2 * deep);
}

#[test]
fn tokens_can_go_to_another_thread() {
    fn is_send<T: Send + Sync>() {}
    is_send::<Piece>();
    is_send::<Token>();
    is_send::<DeclarativeMacro>();
    is_send::<InCall>();
    let file = "fn größe() {}";
    let lexing = std::thread::spawn(move || Piece::lex(file, 0));
    let piece = lexing.join().expect("no panic").expect("tokens");
    assert_eq!(written(&piece, file)[1].1, "größe");
}

#[test]
fn every_token_of_real_files() {
    let ingest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("a folder");
    let mut files = Vec::new();
    rust_files(&ingest.join("syn_parser/src"), &mut files);
    rust_files(&ingest.join("ploke-mbe"), &mut files);
    let read = |file: &PathBuf| check(&std::fs::read_to_string(file).expect("a file"));
    let tokens: usize = files.iter().map(read).sum();
    assert!(tokens > 100_000, "only {tokens} tokens were checked");
}

#[test]
fn line_ends_of_windows_are_not_in_the_text_of_a_comment() {
    let file = "/// One\r\n/** Two\r\nthree */ x";
    let piece = Piece::lex(file, 0).expect("tokens");
    let texts: Vec<_> = piece
        .tokens()
        .iter()
        .filter_map(|token| match token.kind() {
            Some(TokenKind::DocText(text)) => Some(&**text),
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["r\" One\"", "r\" Two\nthree \""]);
}
