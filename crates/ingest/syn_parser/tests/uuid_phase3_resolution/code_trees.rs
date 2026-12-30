//! The tree of a body has every part of it, each at its place.

use syn_parser::ParserOutput;
use syn_parser::parser::bodies::BodyPlace;
use syn_parser::parser::code::*;

use super::body_names::parse_in;

fn trees(output: &ParserOutput) -> Vec<&Code> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    graph.graph.codes.iter().map(|code| &**code).collect()
}

/// Each expression of `fn go`, in the order of the numbers: the sign that says what it does, and all of it.
fn expressions(edition: &str, code: &str) -> Vec<String> {
    let text = format!("// before\nfn go() {{ {code} }}\n");
    let start = text.find("fn").expect("a function");
    let output = parse_in(edition, &text);
    let all = trees(&output);
    let [tree] = all[..] else {
        panic!("{} trees", all.len())
    };
    let at = |place: BodyPlace| &text[start + place.start as usize..start + place.end as usize];
    let mut found: Vec<_> = tree
        .exprs
        .iter()
        .map(|(id, _)| format!("{} | {}", at(tree.sign(id)), at(tree.whole(id))))
        .collect();
    assert_eq!(found.pop(), Some(format!("{{ | {{ {code} }}")));
    assert!(!format!("{tree:?}").contains("Unread"), "{code}");
    found
}

#[test]
fn each_expression_has_its_sign_and_all_of_it() {
    for (code, wanted) in [
        (
            "a::b::<u8>(1)",
            &["a::b::<u8> | a::b::<u8>", "1 | 1", "( | a::b::<u8>(1)"][..],
        ),
        (
            "x.f::<T>(y).g",
            &["x | x", "y | y", "f | x.f::<T>(y)", "g | x.f::<T>(y).g"],
        ),
        (
            "(x + 1).f()",
            &["x | x", "1 | 1", "+ | (x + 1)", "f | (x + 1).f()"],
        ),
        (
            "x.0[i]?",
            &["x | x", "0 | x.0", "i | i", "[ | x.0[i]", "? | x.0[i]?"],
        ),
        (
            "*x += !y",
            &["x | x", "* | *x", "y | y", "! | !y", "+= | *x += !y"],
        ),
        (
            "a && b == c",
            &["a | a", "b | b", "c | c", "== | b == c", "&& | a && b == c"],
        ),
        ("x = -1", &["x | x", "1 | 1", "- | -1", "= | x = -1"]),
        (
            "&mut x as *mut u8",
            &["x | x", "& | &mut x", "as | &mut x as *mut u8"],
        ),
        ("&raw const x", &["x | x", "& | &raw const x"]),
        ("move |a: u8| a", &["a | a", "| | move |a: u8| a"]),
        (
            "L { a: 1, ..b }",
            &["1 | 1", "b | b", "L | L { a: 1, ..b }"],
        ),
        (
            "(a, [b, c], [d; 2])",
            &[
                "a | a",
                "b | b",
                "c | c",
                "[ | [b, c]",
                "d | d",
                "2 | 2",
                "[ | [d; 2]",
                "( | (a, [b, c], [d; 2])",
            ],
        ),
        ("a..=b", &["a | a", "b | b", "..= | a..=b"]),
        ("..", &[".. | .."]),
        (
            "if let A = x { } else { y }",
            &[
                "x | x",
                "let | let A = x",
                "{ | { }",
                "y | y",
                "{ | { y }",
                "if | if let A = x { } else { y }",
            ],
        ),
        (
            "'a: loop { break 'a 1 }",
            &[
                "1 | 1",
                "break | break 'a 1",
                "{ | { break 'a 1 }",
                "loop | 'a: loop { break 'a 1 }",
            ],
        ),
        (
            "while x { continue }",
            &[
                "x | x",
                "continue | continue",
                "{ | { continue }",
                "while | while x { continue }",
            ],
        ),
        (
            "for a in b { return c }",
            &[
                "b | b",
                "c | c",
                "return | return c",
                "{ | { return c }",
                "for | for a in b { return c }",
            ],
        ),
        (
            "match x { 1 if y => z, _ => m!(q) }",
            &[
                "x | x",
                "1 | 1",
                "y | y",
                "z | z",
                "m!(q) | m!(q)",
                "match | match x { 1 if y => z, _ => m!(q) }",
            ],
        ),
        ("unsafe { x }", &["x | x", "{ | unsafe { x }"]),
        (
            "let a: [u8; 3] = b else { c };",
            &["b | b", "3 | 3", "c | c", "{ | { c }"],
        ),
    ] {
        assert_eq!(expressions("2021", code), wanted, "{code}");
    }
    let wanted = ["x | x", "await | x.await", "{ | async move { x.await }"];
    assert_eq!(expressions("2021", "async move { x.await }"), wanted);
    // An older version of `syn` reads this edition
    let wanted = ["x | x", "1 | 1", "+ | (x + 1)", "f | (x + 1).f()"];
    assert_eq!(expressions("2015", "(x + 1).f()"), wanted);
}

fn tree_of(text: &str) -> Code {
    let output = parse_in("2021", text);
    let all = trees(&output);
    let [tree] = all[..] else {
        panic!("{} trees", all.len())
    };
    tree.clone()
}

/// What a name holds can be followed from where it is made.
#[test]
fn a_local_name_knows_where_its_value_comes_from() {
    let tree = tree_of(
        "fn go(a: u8) { let mut b = 1; let c; for d in 2 {} let f = |e| 3; match 4 { g => {} } }",
    );
    let found = tree.locals.iter().map(|(_, local)| {
        let from = match local.from {
            Origin::Param => "param".to_string(),
            Origin::Later => "later".to_string(),
            Origin::Value(id) => format!("value {:?}", literal(&tree, id)),
            Origin::PartOf(id) => format!("part of {:?}", literal(&tree, id)),
        };
        format!(
            "{} {from}{}",
            tree.text(local.name),
            if local.is_mut { " mut" } else { "" }
        )
    });
    let wanted = [
        "a param",
        "b value Some(\"1\") mut",
        "c later",
        "d part of Some(\"2\")",
        "e param",
        "f value None",
        "g value Some(\"4\")",
    ];
    assert_eq!(found.collect::<Vec<_>>(), wanted);
}

fn literal(tree: &Code, id: ExprId) -> Option<&str> {
    match &tree.exprs[id] {
        Expr::Literal(Literal::Int { digits, .. }) => Some(tree.text(*digits)),
        _ => None,
    }
}

#[test]
fn what_a_cfg_leaves_out_is_not_in_the_tree() {
    let tree = tree_of(
        "fn go() { #[cfg(windows)] a(); f(#[cfg(windows)] b, c); match d { #[cfg(windows)] e => {} _ => {} }
         #[cfg(windows)] fn g() {} #[cfg(windows)] use h; #[cfg(windows)] let i = 1; }",
    );
    let names: Vec<_> = tree
        .paths
        .iter()
        .map(|(_, path)| tree.text(path.names[0]))
        .collect();
    assert_eq!(names, ["f", "c", "d"]);
}

#[test]
fn a_block_has_its_items_and_imports() {
    let tree = tree_of(
        "fn go() { use a::{self, b as c, d::*, e as _}; fn f(&self, g: u8) -> u8 { 1 } struct H(u8);
         impl I for H { const J: u8 = 1; } mod k {} extern { fn l(); } m! { fn n() {} } }",
    );
    let blocks: Vec<_> = tree.blocks.iter().map(|(_, block)| block).collect();
    let block = blocks.last().expect("the outermost block");
    let imports = block.imports.iter().map(|import| {
        let path: Vec<_> = import.path.iter().map(|name| tree.text(*name)).collect();
        let brings = match import.brings {
            Brings::Name(name) => tree.text(name),
            Brings::Nameless => "_",
            Brings::All => "*",
        };
        format!("{} {brings}", path.join("::"))
    });
    let wanted = ["a a", "a::b c", "a::d *", "a::e _"];
    assert_eq!(imports.collect::<Vec<_>>(), wanted);
    let items = block.items.iter().map(|item| {
        let kind = match &item.kind {
            ItemKind::Function(_) => "fn",
            ItemKind::Struct { .. } => "struct",
            ItemKind::Impl { .. } => "impl",
            ItemKind::Module => "mod",
            ItemKind::Foreign(_) => "extern",
            other => panic!("{other:?}"),
        };
        (kind, item.name.map(|name| tree.text(name)))
    });
    let wanted = [
        ("fn", Some("f")),
        ("struct", Some("H")),
        ("impl", None),
        ("mod", Some("k")),
        ("extern", None),
    ];
    assert_eq!(items.collect::<Vec<_>>(), wanted);
    let made: Vec<_> = block
        .made_names
        .iter()
        .map(|name| tree.text(*name))
        .collect();
    assert_eq!(made, ["fn", "n"]);
}

// Outside of this tree, the owner and a number name an expression.
#[test]
fn the_same_source_gives_the_same_numbers() {
    let text = "fn go() { let a = f(1); a.g(|b| b + 2) }";
    let (first, again) = (tree_of(text), tree_of(&format!("// moved\n{text}")));
    assert_eq!(first, again);
}

/// Its code was read from what the call made, which has other spaces.
#[test]
#[cfg(feature = "expand_macros")]
fn places_are_right_in_code_that_a_macro_only_passes_on() {
    let text = "\
macro_rules! as_is { ($($item:item)*) => { $($item)* }; }
as_is! {
    pub  fn  go ( a : & & u8 ) { // comment
        a . f :: < u8 > ( & & 1 ,  b ! ( ) ) ;
    }
}
";
    let output = parse_in("2021", text);
    let all = trees(&output);
    let [tree] = all[..] else {
        panic!("{} trees", all.len())
    };
    let start = text.find("pub").expect("the function");
    let at = |place: BodyPlace| &text[start + place.start as usize..start + place.end as usize];
    let exprs = tree.exprs.iter();
    let exprs = exprs.map(|(id, _)| (at(tree.sign(id)), at(tree.whole(id))));
    let call = "a . f :: < u8 > ( & & 1 ,  b ! ( ) )";
    let block = format!("{{ // comment\n        {call} ;\n    }}");
    let wanted = [
        ("a", "a"),
        ("1", "1"),
        ("&", "& 1"),
        ("&", "& & 1"),
        ("b ! ( )", "b ! ( )"),
        ("f", call),
        ("{", &block),
    ];
    assert_eq!(exprs.collect::<Vec<_>>(), wanted);
    let (_, block) = tree.blocks.iter().next().expect("a block");
    assert_eq!(at(block.end), "}");
}
