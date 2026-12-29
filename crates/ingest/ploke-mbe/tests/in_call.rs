//! Which items of an expansion are written in the call. The expansions are put together by hand, as a transcriber
//! would: tokens of the macro and of the call, copied with their origin, and fragments in invisible groups.

use ploke_mbe::{
    BridgeError, CrateName, DeclarativeMacro, Depth, Edition, FragmentKind, InCall, NotInCall,
    Piece, Token, parse_tokens, token_range,
};

/// A call in its file, and the rules of its macro.
struct Expansion {
    file: &'static str,
    call: Piece,
    rules: Piece,
    tokens: Vec<Token>,
}

/// The first tokens of the piece that have this text, whatever the space between them.
fn part(piece: &Piece, text: &str) -> Vec<Token> {
    let squeeze = |text: &str| text.replace(char::is_whitespace, "");
    let wanted = squeeze(text);
    let from = |start: usize| {
        let mut found = String::new();
        let tokens = &piece.tokens()[start..];
        let end = tokens.iter().position(|token| {
            found += &squeeze(&token.kind().expect("a visible token").to_string());
            !wanted.starts_with(&found) || found == wanted
        })?;
        (found == wanted).then(|| tokens[..=end].to_vec())
    };
    let found = (0..piece.tokens().len()).find_map(from);
    found.unwrap_or_else(|| panic!("no `{text}`"))
}

impl Expansion {
    /// `file` is one call in `{}`.
    fn new(file: &'static str, rules: &str) -> Self {
        let start = file.find('{').expect("a call") + 1;
        let end = file.rfind('}').expect("a call");
        Self {
            file,
            call: Piece::lex(&file[start..end], start).expect("tokens"),
            rules: Piece::lex(rules, 0).expect("tokens"),
            tokens: Vec::new(),
        }
    }

    fn made(mut self, text: &str) -> Self {
        self.tokens.extend(part(&self.rules, text));
        self
    }

    /// `$x:tt` or `$x:ident`
    fn copied(mut self, text: &str) -> Self {
        self.tokens.extend(part(&self.call, text));
        self
    }

    /// `$x:item` and most others
    fn fragment(mut self, text: &str) -> Self {
        let inside = part(&self.call, text);
        self.tokens
            .extend(Token::fragment(FragmentKind::Item, &inside));
        self
    }

    /// Reads the items with `syn`, and asks for each whether it is in the call.
    fn found(&self) -> Vec<Result<InCall, NotInCall>> {
        let ranges = parse_tokens(&self.tokens, |input| {
            let file: syn::File = input.parse()?;
            Ok(file.items.iter().map(token_range).collect::<Vec<_>>())
        });
        let ranges = ranges.expect("the expansion is items");
        let find = |range: Option<std::ops::Range<usize>>| {
            InCall::find(&self.tokens[range.expect("an item has tokens")], &self.call)
        };
        ranges.into_iter().map(find).collect()
    }

    /// For each item its text in the file and the added attributes.
    fn written(&self) -> Vec<(&str, Vec<String>)> {
        let show = |found: Result<InCall, NotInCall>| {
            let found = found.expect("written in the call");
            let added = found.added().iter().map(ToString::to_string).collect();
            (&self.file[found.written()], added)
        };
        self.found().into_iter().map(show).collect()
    }
}

#[test]
fn cfg_rt_of_tokio() {
    let expansion = Expansion::new(
        "// größe\ncfg_rt! { pub fn spawn() {} /// Text\n #[must_use] pub(crate) mod task; }",
        "($($item:item)*) => { $(
            #[cfg(feature = \"rt\")] #[cfg_attr(docsrs, doc(cfg(feature = \"rt\")))] $item
        )* }",
    );
    let first = "#[cfg(feature = \"rt\")]";
    let second = "#[cfg_attr(docsrs, doc(cfg(feature = \"rt\")))]";
    let expansion = expansion
        .made(first)
        .made(second)
        .fragment("pub fn spawn() {}")
        .made(first)
        .made(second)
        .fragment("#[doc = r\" Text\"] #[must_use] pub(crate) mod task;");
    let added = vec![
        "#[cfg(feature=\"rt\")]".to_owned(),
        "#[cfg_attr(docsrs,doc(cfg(feature=\"rt\")))]".to_owned(),
    ];
    assert_eq!(
        expansion.written(),
        [
            ("pub fn spawn() {}", added.clone()),
            ("/// Text\n #[must_use] pub(crate) mod task;", added),
        ]
    );
}

#[test]
fn cfg_windows_of_tokio() {
    let expansion = Expansion::new(
        "cfg_windows! { impl Handle { fn raw<'a>(&'a self) -> &'a Vec<Vec<u8>> { &self.0 } } }",
        "#[cfg(any(all(doc, docsrs), windows))] #[cfg_attr(docsrs, doc(cfg(windows)))] $item",
    )
    .made("#[cfg(any(all(doc, docsrs), windows))]")
    .made("#[cfg_attr(docsrs, doc(cfg(windows)))]")
    .fragment("impl Handle { fn raw<'a>(&'a self) -> &'a Vec<Vec<u8>> { &self.0 } }");
    assert_eq!(
        expansion.written(),
        [(
            "impl Handle { fn raw<'a>(&'a self) -> &'a Vec<Vec<u8>> { &self.0 } }",
            vec![
                "#[cfg(any(all(doc,docsrs),windows))]".to_owned(),
                "#[cfg_attr(docsrs,doc(cfg(windows)))]".to_owned(),
            ]
        )]
    );
}

const AST_STRUCT: &str = "$(#[$attr:meta])* $pub:ident $struct:ident $name:ident $body:tt
    => { #[cfg(feature = \"full\")] $(#[$attr])* $pub $struct $name $body }";

#[test]
fn ast_struct_of_syn() {
    // The macro takes the attributes apart and writes their `#[ ]` anew. They still stand in the call.
    let expansion = Expansion::new(
        "ast_struct! { /// An \"abstract\" tree.\n #[non_exhaustive] pub struct Abi { pub name: u8, } }",
        AST_STRUCT,
    )
    .made("#[")
    .fragment("doc = r#\" An \"abstract\" tree.\"#")
    .made("]")
    .made("#[")
    .fragment("non_exhaustive")
    .made("]")
    .copied("pub struct Abi { pub name: u8, }");
    let text = "/// An \"abstract\" tree.\n #[non_exhaustive] pub struct Abi { pub name: u8, }";
    assert_eq!(expansion.written(), [(text, vec![])]);
}

#[test]
fn ast_struct_of_syn_with_full() {
    // `#full` stands inside the text of the item, and the item does not have it.
    let expansion = Expansion::new(
        "ast_struct! { /// Text\n pub struct Block #full { pub name: u8 } }",
        AST_STRUCT,
    )
    .made("#[cfg(feature = \"full\")]")
    .made("#[")
    .fragment("doc = r\" Text\"")
    .made("]")
    .copied("pub struct Block")
    .copied("{ pub name: u8 }");
    let brace = 9 + 8 + 3;
    assert_eq!(expansion.found(), [Err(NotInCall::Broken { token: brace })]);
}

#[test]
fn attributes_between_those_of_the_call() {
    let expansion = Expansion::new(
        "m! { #[a] pub struct S; }",
        "$(#[$a:meta])* $i:item => { $(#[$a])* #[b] $i }",
    )
    .made("#[")
    .fragment("a")
    .made("]")
    .made("#[b]")
    .copied("pub struct S;");
    let expected = ("#[a] pub struct S;", vec!["#[b]".to_owned()]);
    assert_eq!(expansion.written(), [expected]);
}

#[test]
fn an_attribute_made_of_a_part_of_the_call_is_added() {
    // `feature!` of tokio: the condition is written once, as `#![..]`.
    let expansion = Expansion::new(
        "feature! { #![unix] pub struct S; }",
        "#![$meta:meta] $($item:item)* => { $(#[cfg($meta)] $item)* }",
    )
    .made("#[cfg(")
    .fragment("unix")
    .made(")]")
    .fragment("pub struct S;");
    let expected = ("pub struct S;", vec!["#[cfg(unix)]".to_owned()]);
    assert_eq!(expansion.written(), [expected]);
}

#[test]
fn an_item_only_half_written() {
    let rules = "$name:ident $body:block => { pub fn $name() $body } pub struct $name;";
    let expansion = Expansion::new("m! { run { 1 + 1 } }", rules)
        .made("pub fn")
        .copied("run")
        .made("()")
        .fragment("{ 1 + 1 }")
        .made("pub struct")
        .copied("run")
        .made(";");
    let foreign = Err(NotInCall::Foreign { token: 0 });
    assert_eq!(expansion.found(), [foreign.clone(), foreign]);

    // Also if the call has the same words, and if only the last token is made.
    let expansion = Expansion::new("m! { pub struct S }", "$($t:tt)* => { $($t)*; }")
        .copied("pub struct S")
        .made(";");
    let expected = Err(NotInCall::Foreign { token: 3 });
    assert_eq!(expansion.found(), [expected]);
}

#[test]
fn an_item_with_a_gap_or_in_another_order() {
    let call = "m! { fn f(a: u8, skip b: u8) {} #[a] #[b] struct S; }";
    let expansion = Expansion::new(call, "")
        .copied("fn f(a: u8,")
        .copied("b: u8) {}")
        .copied("#[b]")
        .copied("#[a]")
        .copied("struct S;");
    assert_eq!(
        expansion.found(),
        [
            Err(NotInCall::Broken { token: 7 }),
            Err(NotInCall::Broken { token: 4 }),
        ]
    );
}

#[test]
fn an_item_of_another_call() {
    let one = Expansion::new("m! { struct S; }", "").copied("struct S;");
    let two = Expansion::new("m! { struct S; }", "");
    assert!(InCall::find(&one.tokens, &one.call).is_ok());
    let foreign = Err(NotInCall::Foreign { token: 0 });
    assert_eq!(InCall::find(&one.tokens, &two.call), foreign);
    assert_eq!(InCall::find(&[], &one.call), Err(NotInCall::Empty));
}

#[test]
fn fragments_stay_one_part_for_syn() {
    let expansion = Expansion::new("m! { 1 + 2 }", "* 2")
        .fragment("1 + 2")
        .made("* 2");
    let read = |input: syn::parse::ParseStream| {
        let product: syn::ExprBinary = input.parse()?;
        Ok((token_range(&product.left), token_range(&product)))
    };
    assert_eq!(
        parse_tokens(&expansion.tokens, read),
        Ok((Some(0..5), Some(0..7)))
    );
}

#[test]
fn punctuation_is_joined_only_if_written_so() {
    // In `=$x` the `=` is followed by the `$`. With `>` for `$x` that must not become `=>`.
    let expansion = Expansion::new("m! { > => }", "=$x").made("=").copied(">");
    let arrow = |input: syn::parse::ParseStream| input.parse::<syn::Token![=>]>().map(|_| ());
    let error = parse_tokens(&expansion.tokens, arrow).expect_err("two tokens");
    assert!(matches!(error, BridgeError::Syntax { token: Some(0), .. }));
    let written = part(&expansion.call, "=>");
    assert_eq!(parse_tokens(&written, arrow), Ok(()));
}

#[test]
fn faults_of_the_bridge_have_a_place() {
    let read =
        |tokens: &[Token]| parse_tokens(tokens, |input| input.parse::<syn::File>().map(|_| ()));
    let piece = Piece::lex("struct S; struct 1; ( ]", 0);
    assert!(piece.is_err());
    let piece = Piece::lex("struct S; struct 1; ()", 0).expect("tokens");
    let tokens = piece.tokens();
    let error = read(&tokens[..6]).expect_err("no name");
    assert!(matches!(error, BridgeError::Syntax { token: Some(4), .. }));
    let error = read(&tokens[..2]).expect_err("no end");
    assert!(matches!(error, BridgeError::Syntax { token: None, .. }));
    assert_eq!(
        read(&tokens[6..7]),
        Err(BridgeError::Unbalanced { token: 0 })
    );
    assert_eq!(
        read(&tokens[7..]),
        Err(BridgeError::Unbalanced { token: 0 })
    );
}

#[test]
fn a_part_without_tokens_has_no_range() {
    let piece = Piece::lex("fn f() {}", 0).expect("tokens");
    let read = |input: syn::parse::ParseStream| {
        let function: syn::ItemFn = input.parse()?;
        let made: syn::Ident = syn::parse_quote!(made);
        Ok([
            token_range(&function.vis),
            token_range(&made),
            token_range(&function.block),
        ])
    };
    assert_eq!(
        parse_tokens(piece.tokens(), read),
        Ok([None, None, Some(4..6)])
    );
}

#[test]
fn an_inner_attribute_made_an_outer_one_is_added() {
    // `#[unix]` does not stand in the call, only `![unix]` does.
    let expansion = Expansion::new("m! { #![unix] pub struct S; }", "#![$m:meta] => { #[$m] }")
        .made("#[")
        .fragment("unix")
        .made("]")
        .copied("pub struct S;");
    let expected = ("pub struct S;", vec!["#[unix]".to_owned()]);
    assert_eq!(expansion.written(), [expected]);
}

#[test]
fn a_group_must_close_as_it_opened() {
    let piece = Piece::lex("(a) [b]", 0).expect("tokens");
    let (open, rest) = piece.tokens().split_at(2);
    let mixed = [open, &rest[3..]].concat();
    let read = parse_tokens(&mixed, |input| {
        input.parse::<proc_macro2::TokenStream>().map(|_| ())
    });
    assert_eq!(read, Err(BridgeError::Unbalanced { token: 2 }));
}

/// Reads the output of one call as items, and shows them as `syn` has them.
fn expanded(rules: &str, call: &str) -> String {
    let rules = Piece::lex(rules, 0).expect("tokens");
    let called = DeclarativeMacro::read("m", rules.tokens(), Edition::E2021, &CrateName::home());
    let call = Piece::lex(call, 0).expect("tokens");
    let expansion = called
        .expect("rules")
        .expand(call.tokens(), Depth::default());
    let expansion = expansion.expect("an expansion");
    let read = parse_tokens(expansion.tokens(), |input| {
        let file: syn::File = input.parse()?;
        Ok(quote::ToTokens::to_token_stream(&file).to_string())
    });
    read.expect("items")
}

#[test]
fn statements_and_blocks_need_no_semicolon_behind_them() {
    // As in the benchmarks of itertools, and in icu_normalizer.
    let shown = expanded(
        "({ $($s:stmt;)* } $b:block) => { fn f() { $($s)* $b let c = $b; $b } }",
        "{ let a = S { b: 1 }; a.b(); struct S;; } { 2 }",
    );
    assert_eq!(
        shown,
        "fn f () { let a = S { b : 1 } ; a . b () ; struct S ; { 2 } let c = { 2 } ; { 2 } }"
    );
}

#[test]
fn a_fragment_is_not_wrapped_twice_as_its_own_kind() {
    let give = |kind: &str| {
        let rules = Piece::lex(&format!("($x:{kind}) => {{ $x }}"), 0).expect("tokens");
        DeclarativeMacro::read("m", rules.tokens(), Edition::E2021, &CrateName::home())
            .expect("rules")
    };
    let call = Piece::lex("3", 0).expect("tokens");
    let expand = |called: DeclarativeMacro, tokens: &[Token]| {
        let expansion = called.expand(tokens, Depth::default());
        expansion.expect("an expansion").tokens().to_vec()
    };
    // The number, and the two ends of the group.
    let once = expand(give("literal"), call.tokens());
    assert_eq!(once.len(), 3);
    assert_eq!(expand(give("literal"), &once), once);
    // As an expression it is another kind.
    assert_eq!(expand(give("expr"), &once).len(), 5);
}
