//! Calls and what they make. The expected texts are written by hand, and rustc reads each call the same way.

use ploke_mbe::{
    DefinitionError, Edition, ExpandError, Fragment, PackageIndex, Rules, Tokens, Toolchain,
};
use syn::Item;

/// The last call in a source that has only `macro_rules!` definitions and calls of them. A call may
/// make a call as its only item, which is then expanded too.
fn expand_in(edition: Edition, source: &str) -> Result<String, ExpandError> {
    let file = syn::parse_file(source).expect("the source parses");
    let mut rules: Vec<(String, Rules)> = Vec::new();
    let mut made = None;
    for item in file.items {
        let Item::Macro(item) = item else {
            panic!("only macros in the source of a test");
        };
        let tokens = Tokens::written(item.mac.tokens, source);
        if let Some(name) = item.ident {
            let definition = Rules::new(tokens, edition).expect("a definition");
            rules.push((name.to_string(), definition));
            continue;
        }
        let mut name = item.mac.path.get_ident().expect("a name").to_string();
        let mut argument = tokens;
        loop {
            let (_, called) = rules
                .iter()
                .rev()
                .find(|(known, _)| *known == name)
                .expect("a macro");
            let result = called.expand(&argument, PackageIndex(0))?;
            let text = result.text().to_string();
            let inner = syn::parse_file(&text)
                .ok()
                .and_then(|file| match &*file.items {
                    [Item::Macro(call)] if call.ident.is_none() => Some(call.clone()),
                    _ => None,
                });
            let Some(inner) = inner else {
                made = Some(text);
                break;
            };
            name = inner.mac.path.get_ident().expect("a name").to_string();
            let brackets = inner.mac.delimiter.span();
            let (start, end) = (
                brackets.open().byte_range().end,
                brackets.close().byte_range().start,
            );
            argument = result.part(start..end);
        }
    }
    Ok(made.expect("a call"))
}

/// Without a difference in spaces.
fn words(text: &str) -> String {
    let stream: proc_macro2::TokenStream = text.parse().expect("tokens");
    stream.to_string()
}

#[track_caller]
fn makes(source: &str, expected: &str) {
    makes_in(Edition::E2021, source, expected);
}

#[track_caller]
fn makes_in(edition: Edition, source: &str, expected: &str) {
    let made = expand_in(edition, source).expect("a result");
    assert_eq!(words(&made), words(expected));
}

#[track_caller]
fn fails(source: &str) -> ExpandError {
    expand_in(Edition::E2021, source).expect_err("no result")
}

#[test]
fn lists_and_nested_lists() {
    makes(
        "macro_rules! m { ($($n:ident($($p:ident: $t:ty),* $(,)?) $(-> $r:ty)?;)+) => { $(fn $n($($p: $t),*) $(-> $r)? {})+ } }
         m! { a(); b(x: u8,) -> Vec<u8>; }",
        "fn a() {} fn b(x: u8) -> Vec<u8> {}",
    );
    makes(
        "macro_rules! m { ($([$([$($x:ident)*])*])*) => { $($($(struct $x;)*)*)* } } m! { [[A B] [C]] [] [[]] }",
        "struct A; struct B; struct C;",
    );
    // A name outside of the repetition is the same in each round
    makes(
        "macro_rules! m { ($t:ty; $($a:ident),*) => { $(struct $a($t);)* } } m! { u8; A, B }",
        "struct A(u8); struct B(u8);",
    );
}

#[test]
fn separators_of_several_characters() {
    makes(
        "macro_rules! m { ($($a:ident)=>*; $($b:ident)&&*) => { type A = ($($a),*); type B = ($($b),*); } } m! { P => Q; R && S }",
        "type A = (P, Q); type B = (R, S);",
    );
}

#[test]
fn characters_that_stand_together_are_one_token() {
    let rules = "macro_rules! m { ($a:ident > > $b:ident) => { struct Two; }; ($a:ident >> $b:ident) => { struct One; } }";
    makes(&format!("{rules} m! {{ a >> b }}"), "struct One;");
    makes(&format!("{rules} m! {{ a > > b }}"), "struct Two;");
    makes(
        "macro_rules! m { ($a:tt $b:tt $c:tt) => { struct Three; }; ($($a:tt)*) => { struct Other; } } m! { a ..= b }",
        "struct Three;",
    );
    // A type ends inside of `>>>`
    makes(
        "macro_rules! m { (<$t:ty> $n:ident) => { struct $n($t); } } m! { <Vec<Vec<u8>>> A }",
        "struct A(Vec<Vec<u8>>);",
    );
}

#[test]
fn an_unreadable_fragment_ends_the_call() {
    // The second rule would fit, but rustc does not try it
    let error = fails("macro_rules! m { ($e:expr) => {}; ($i:ident +) => {} } m! { x + }");
    let ExpandError::Unparsable { kind, found, .. } = error else {
        panic!("{error}");
    };
    assert_eq!((kind, &*found), (Fragment::Expr2021, "x"));
    // Here the first rule is given up before a fragment is read
    makes(
        "macro_rules! m { ($e:ty) => { struct A; }; (fn $i:ident) => { struct B; }; (enum $i:ident) => { struct C; } } m! { enum x }",
        "struct C;",
    );
}

#[test]
fn a_call_with_two_meanings_is_an_error() {
    for call in [
        "macro_rules! m { ($($i:ident)* $j:ident) => {} } m! { a b }",
        "macro_rules! m { ($($i:ident)* x) => {} } m! { a x }",
        "macro_rules! m { ($(($i:ident)),* $(($e:expr)),*) => {} } m! { (a) }",
    ] {
        let error = fails(call);
        assert!(matches!(error, ExpandError::TwoWays { .. }), "{error}");
    }
}

#[test]
fn faults_in_the_use_of_a_rule() {
    let lengths =
        "macro_rules! m { ($($a:ident)*; $($b:ident)*) => { $(type $a = $b;)* } } m! { A B; C }";
    assert_eq!(fails(lengths), ExpandError::DifferentLengths(2, 1));
    let still = "macro_rules! m { ($($a:ident)*) => { struct $a; } } m! { A }";
    let name = "a".to_string();
    assert_eq!(fails(still), ExpandError::StillRepeats { name });
    let nothing = "macro_rules! m { ($a:ident) => { $(struct $a;)* } } m! { A }";
    assert_eq!(fails(nothing), ExpandError::NothingRepeats);
    let found = "the end".to_string();
    assert_eq!(
        fails("macro_rules! m { ($v:vis) => {} } m! {}"),
        ExpandError::NoRule { found }
    );
}

#[test]
fn a_fragment_is_one_thing_for_the_next_macro() {
    let inner = "macro_rules! n { (1) => { struct Token; }; ($e:expr) => { struct Whole; } }";
    makes(
        &format!("{inner} macro_rules! m {{ ($e:expr) => {{ n! {{ $e }} }} }} m! {{ 1 }}"),
        "struct Whole;",
    );
    makes(
        &format!("{inner} macro_rules! m {{ ($e:tt) => {{ n! {{ $e }} }} }} m! {{ 1 }}"),
        "struct Token;",
    );
    makes(
        "macro_rules! n { (Vec<$t:ty>) => { struct Looked; }; ($t:ty) => { struct Whole($t); } }
         macro_rules! m { ($t:ty) => { n! { $t } } } m! { Vec<u8> }",
        "struct Whole(Vec<u8>);",
    );
    // A literal stays one, also behind `$e:expr`
    makes(
        "macro_rules! n { ($l:literal) => { const A: i8 = $l; } } macro_rules! m { ($e:expr) => { n! { $e } } } m! { 5 }",
        "const A: i8 = 5;",
    );
}

#[test]
fn a_fragment_keeps_its_meaning_in_the_text() {
    makes(
        "macro_rules! m { ($e:expr, $l:literal) => { const A: i8 = $e * $l; const B: i8 = $l; } } m! { 1 + 2, -1 }",
        "const A: i8 = (1 + 2) * (-1); const B: i8 = (-1);",
    );
    makes(
        "macro_rules! m { ($e:expr) => { const A: i8 = $e * 2; } } m! { f(1).g[0] }",
        "const A: i8 = f(1).g[0] * 2;",
    );
    makes(
        "macro_rules! m { ($t:ty) => { type A<'a> = &'a $t; } } m! { dyn Send + Sync }",
        "type A<'a> = &'a (dyn Send + Sync);",
    );
    // Without the parentheses, `<` would start the arguments of the type
    makes(
        "macro_rules! m { ($t:ty) => { const A: $t = 1 as $t << 2; } } m! { u32 }",
        "const A: u32 = 1 as (u32) << 2;",
    );
    makes(
        "macro_rules! m { ($s:stmt) => { fn f() { $s } } } m! { let x = 5 }",
        "fn f() { let x = 5; }",
    );
}

#[test]
fn the_edition_of_the_definition_decides() {
    let under =
        "macro_rules! m { ($e:expr) => { struct Expr; }; (_) => { struct Under; } } m! { _ }";
    makes_in(Edition::E2021, under, "struct Under;");
    makes_in(Edition::E2024, under, "struct Expr;");
    let or = "macro_rules! m { ($p:pat | $q:pat) => { struct Two; }; ($p:pat) => { struct One; } } m! { 1 | 2 }";
    makes_in(Edition::E2018, or, "struct Two;");
    let or = "macro_rules! m { ($p:pat) => { struct One; } } m! { 1 | 2 }";
    makes_in(Edition::E2021, or, "struct One;");
}

#[test]
fn keywords_are_names_for_a_macro() {
    makes(
        "macro_rules! m { ($k:ident) => { $k A; } } m! { struct }",
        "struct A;",
    );
    makes(
        "macro_rules! m { ($i:ident) => { struct A; }; (_) => { struct B; } } m! { _ }",
        "struct B;",
    );
    makes(
        "macro_rules! m { (fn) => { struct A; }; (r#fn) => { struct B; } } m! { r#fn }",
        "struct B;",
    );
}

#[test]
fn comments_for_documentation() {
    makes(
        "macro_rules! m { ($(#[doc = $l:literal])* $i:ident) => { $(#[doc = $l])* struct $i; } }
         m! { /// a \"b\"\n /** c */ A }",
        "#[doc = r#\" a \"b\"\"#] #[doc = r\" c \"] struct A;",
    );
    // rustc does not ask for the comments of a rule, but keeps those in its body
    makes(
        "macro_rules! m { (/// not asked for\n $i:ident) => { /// kept\n struct $i; } } m! { A }",
        "#[doc = r\" kept\"] struct A;",
    );
    makes(
        "macro_rules! m { ($(#[doc = r\" SAFETY:\"])? $i:ident) => { struct $i; } } m! { /// SAFETY:\n A }",
        "struct A;",
    );
}

#[test]
fn macros_that_define_macros() {
    let made = "macro_rules! m { ($name:ident $d:tt) => { macro_rules! $name { ($d($d x:ident)*) => { $d(struct $d x;)* } } } } m! { k $ }";
    makes(
        made,
        "macro_rules! k { ($($x:ident)*) => { $(struct $x;)* } }",
    );
    // `$b` is no name of the outer macro, `$a` is
    makes(
        "macro_rules! m { ($a:ident) => { macro_rules! k { ($a $b:ident) => { struct $b; } } } } m! { x }",
        "macro_rules! k { (x $b:ident) => { struct $b; } }",
    );
}

/// Everything that a macro or `include!` puts there has the same place, and not only a comment.
#[test]
fn an_attribute_in_a_made_definition_is_no_comment() {
    let source = "($(#[$attr:meta])* $i:ident) => { $(#[$attr])* struct $i; }";
    let made = Tokens::made(source).expect("tokens");
    let rules = Rules::new(made, Edition::E2021).expect("a definition");
    let call = Tokens::lex("#[a] #[b] A", 0..11).expect("tokens");
    let result = rules.expand(&call, PackageIndex(0)).expect("a result");
    assert_eq!(words(result.text()), words("#[a] #[b] struct A;"));

    let source = "(/// not asked for\n $i:ident) => { struct $i; }";
    let made = Tokens::made(source).expect("tokens");
    let rules = Rules::new(made, Edition::E2021).expect("a definition");
    let call = Tokens::lex("A", 0..1).expect("tokens");
    let result = rules.expand(&call, PackageIndex(0)).expect("a result");
    assert_eq!(words(result.text()), words("struct A;"));
}

/// It would repeat for ever. rustc: "repetition matches empty token tree".
#[test]
fn a_repetition_of_nothing_is_refused() {
    let rules = |source: &str| {
        let stream = source.parse().expect("tokens");
        Rules::new(Tokens::written(stream, source), Edition::E2021).map(drop)
    };
    for source in [
        "($()*) => {}",
        "($(/// text\n)+) => {}",
        "($($v:vis)*) => {}",
        "($($($i:ident)*)*) => {}",
        "($($($i:ident)? $v:vis)*) => {}",
    ] {
        let refused = Err(DefinitionError::RepeatsNothing);
        assert_eq!(rules(source), refused, "{source}");
    }
    for source in [
        "($(),*) => {}",
        "($($($i:ident)+)*) => {}",
        "($($v:vis $i:ident)*) => {}",
        "($([$($i:ident)*])*) => {}",
    ] {
        assert_eq!(rules(source), Ok(()), "{source}");
    }
}

#[test]
fn visibility_can_be_empty() {
    makes(
        "macro_rules! m { ($($v:vis $n:ident: $t:ty),*) => { struct A { $($v $n: $t),* } } } m! { pub a: u8, b: u8, pub(crate) c: u8, pub(in x) d: u8 }",
        "struct A { pub a: u8, b: u8, pub(crate) c: u8, pub(in x) d: u8 }",
    );
    // `pub (u8)` is a public field and no visibility with a path
    makes(
        "macro_rules! m { ($v:vis $t:ty) => { struct A($v $t); } } m! { pub (u8) }",
        "struct A(pub (u8));",
    );
}

#[test]
fn unstable_syntax_is_named() {
    let rules = |source: &str| {
        let stream = source.parse().expect("tokens");
        Rules::new(Tokens::written(stream, source), Edition::E2021)
    };
    let unsupported = |text: &str| Err(DefinitionError::Unsupported(text.to_string()));
    assert_eq!(
        rules("($($i:ident)*) => { ${length($i)} }"),
        unsupported("${length($i)}")
    );
    assert_eq!(
        rules("($($i:ident)*) => { ${count($other)} }"),
        unsupported("${count($other)}")
    );
    assert_eq!(rules("($$ i) => {}"), unsupported("$$"));
    let (name, kind) = ("i".to_string(), "thing".to_string());
    assert_eq!(
        rules("($i:thing) => {}"),
        Err(DefinitionError::NoSuchFragment { name, kind })
    );
    // The stable rustc refuses the definition also if a call needs only the other rule
    let unstable = |text: &str| Err(DefinitionError::Unstable(text.to_string()));
    let cases = [
        ("($($i:ident)*) => { ${count($i)} }", "`${count($i)}`"),
        (
            "(a) => {}; ($($i:ident)*) => { $(${index()})* }",
            "`${index()}`",
        ),
        ("($i:ident) => { $$ i }", "`$$`"),
        ("($g:guard) => {}", "`$g:guard`"),
        ("attr() () => {}; () => {}", "a rule `attr`"),
        ("unsafe attr() () => {}; () => {}", "a rule `attr`"),
        ("() => {}; derive() () => {}", "a rule `derive`"),
    ];
    for (source, text) in cases {
        assert_eq!(rules(source), unstable(text), "{source}");
        let tokens = Tokens::written(source.parse().expect("tokens"), source);
        let nightly = Rules::for_toolchain(tokens, Edition::E2021, Toolchain::Nightly);
        assert!(nightly.is_ok(), "{source}");
    }
}

/// What decides later whether an item can be edited.
#[test]
fn each_token_says_where_it_was_written() {
    let source = "m! { /* a */ pub struct Lamp; /// lit\n fn on() {} }";
    let file = syn::parse_file(source).expect("a file");
    let Some(Item::Macro(call)) = file.items.into_iter().next() else {
        panic!("a call");
    };
    let argument = Tokens::written(call.mac.tokens, source);
    let definition = "($($i:item)*) => { $(#[cfg(unix)] $i)* }";
    let stream = definition.parse().expect("tokens");
    let rules = Rules::new(Tokens::written(stream, definition), Edition::E2021);
    let made = rules
        .expect("rules")
        .expand(&argument, PackageIndex(0))
        .expect("a result");
    let written: Vec<_> = (0..made.len())
        .filter_map(|index| {
            let at = made.get(index)?.origin.written()?;
            Some((made.text_of(index), at))
        })
        .collect();
    let at = |word: &str| source.find(word).expect("a word of the source");
    let comment = at("/// lit");
    assert_eq!(
        written,
        [
            ("pub", at("pub")),
            ("struct", at("struct")),
            ("Lamp", at("Lamp")),
            (";", at(";")),
            ("#", comment),
            ("[", comment),
            ("doc", comment),
            ("=", comment),
            ("r\" lit\"", comment),
            ("]", comment),
            ("fn", at("fn")),
            ("on", at("on")),
            ("(", at("()")),
            (")", at("()") + 1),
            ("{", at("{}")),
            ("}", at("{}") + 1),
        ]
    );
}

/// For who reads the text, `$crate` says which crate it is. The next macro gets the tokens as they were.
#[test]
fn the_text_says_which_crate_is_meant() {
    let source = "($t:ty, $p:path) => { use $crate::a; use {$crate::b, c}; use $p as q; $crate::m! { x } \
                  fn f(_: $t) -> impl $crate::T + use<$crate::U> { $crate::é::g(&$crate::X) } struct S; }";
    let lex = |text: &str| Tokens::lex(text, 0..text.len()).expect("tokens");
    let rules = Rules::new(lex(source), Edition::E2021).expect("a definition");
    let inner = Rules::new(lex("() => { u8, $crate::d }"), Edition::E2021);
    let argument = inner
        .expect("a definition")
        .expand(&lex(""), PackageIndex(1));
    let made = rules.expand(&argument.expect("a list"), PackageIndex(2));
    let made = made.expect("items");
    let name = |PackageIndex(number)| (number == 2).then(|| "outer".to_string());
    let named = made.clone().with_crate_names(name);
    let expected = "use ::outer::a; use {outer::b, c}; use crate::d as q; ::outer::m! { x } \
                    fn f(_: u8) -> impl ::outer::T + use< ::outer::U> { ::outer::é::g(& ::outer::X) } struct S;";
    assert_eq!(words(named.text()), words(expected));
    assert_eq!(named.clone().with_crate_names(|_| None), made);

    // Each place in the text still leads to its token.
    let start = |part: &str| named.text().find(part).expect("in the text");
    for (place, package) in [
        (start("::outer ::m"), Some(2)),
        (start("outer ::b"), Some(2)),
        (start("crate ::d"), Some(1)),
        (start("m! { x }"), None),
        (start("struct"), None),
    ] {
        assert_eq!(named.crate_at(place), package.map(PackageIndex), "{place}");
    }
    let call = start("x }");
    assert_eq!(named.part(call..call + 1).text(), "x");
}

#[test]
fn the_rules_of_a_macro_item() {
    let expand = |rules: &str, call: &str| -> Result<String, String> {
        let lex = |text: &str| Tokens::lex(text, 0..text.len()).expect("tokens");
        let rules = Rules::of_item(lex(rules), Edition::E2024).map_err(|e| e.to_string())?;
        let made = rules.expand(&lex(call), PackageIndex(0));
        Ok(made.map_err(|e| e.to_string())?.text().to_string())
    };
    // `macro name($a:ident) { struct $a; }`
    assert_eq!(
        expand("($a:ident) { struct $a; }", "A").as_deref(),
        Ok("struct A;")
    );
    let several = "($a:ident) => { struct $a; }, () => { enum E {} } $(,)?";
    assert!(expand(several, "A").is_err());
    let several = "($a:ident) => { struct $a; }, () => { enum E {} },";
    assert_eq!(expand(several, "").as_deref(), Ok("enum E {}"));
    for wrong in ["() => {}; () => {}", "() {} () {}", "() {},", "()"] {
        assert!(expand(wrong, "").is_err(), "{wrong}");
    }
}
