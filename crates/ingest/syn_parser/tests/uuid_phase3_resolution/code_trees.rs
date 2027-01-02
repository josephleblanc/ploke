//! The tree of a body has every part of it, each at its place.

use syn_parser::ParserOutput;
use syn_parser::parser::bodies::BodyPlace;
use syn_parser::parser::code::*;

use super::body_names::parse_in;

fn trees(output: &ParserOutput) -> Vec<&Code> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    graph.graph.codes.iter().map(|code| &**code).collect()
}

/// Each expression of `fn go`, the parts of one before it: the sign that says what it does, and all of it.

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
    match &tree[id] {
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

/// The block of `mod own { .. }` in `fn go() { .. }`, whose items have no nodes.
fn block_of_module(tree: &Code) -> &Block {
    let mut blocks = tree.blocks.iter().flat_map(|(_, block)| &block.items);
    let own = blocks.find_map(|item| match item.kind {
        ItemKind::Module(id) if item.name.map(|name| tree.text(name)) == Some("own") => Some(id),
        _ => None,
    });
    &tree[own.expect("the module")]
}

/// The text of an item that has a node is no part of the code around it.
#[test]
fn an_item_with_a_node_is_only_named() {
    let output = parse_in(
        "2021",
        "fn go() { struct H(u8); fn f() { g() } #[i::j] enum K {} const L: u8 = 1; impl H { fn m() {} } }",
    );
    let all = trees(&output);
    assert_eq!(all.len(), 4, "`go`, `f`, `L` and `m`");
    let tree = all
        .iter()
        .find(|tree| tree.blocks.iter().count() == 1 && tree.calls.iter().count() == 0);
    let tree = tree.expect("the code of `go`");
    let (_, block) = tree.blocks.iter().next().expect("one block");
    let items = block.items.iter().map(|item| match item.kind {
        ItemKind::InGraph { is_type, is_value } => {
            (item.name.map(|name| tree.text(name)), is_type, is_value)
        }
        ref other => panic!("{other:?}"),
    });
    let wanted = [
        (Some("H"), true, true),
        (Some("f"), false, true),
        (Some("K"), true, false),
        (Some("L"), false, true),
        (None, false, false),
    ];
    assert_eq!(items.collect::<Vec<_>>(), wanted);
    assert!(tree.attributes.is_empty());
}

#[test]
fn a_block_has_its_items_and_imports() {
    let tree = tree_of(
        "fn go() { mod own { use a::{self, self as g, b as c, d::*, e as _}; fn f(&self, g: u8) -> u8 { 1 } struct H(u8);
         impl I for H { const J: u8 = 1; } mod k {} extern { fn l(); } m! { fn n() {} } } }",
    );
    let block = block_of_module(&tree);
    let imports = block.imports.iter().map(|import| {
        let path: Vec<_> = import.path.iter().map(|name| tree.text(*name)).collect();
        let brings = match import.brings {
            Brings::Name(name) => tree.text(name).to_string(),
            Brings::OnlyType(name) => format!("only type {}", tree.text(name)),
            Brings::Nameless => "_".to_string(),
            Brings::All => "*".to_string(),
        };
        format!("{} {brings}", path.join("::"))
    });
    let wanted = [
        "a only type a",
        "a only type g",
        "a::b c",
        "a::d *",
        "a::e _",
    ];
    assert_eq!(imports.collect::<Vec<_>>(), wanted);
    let items = block.items.iter().map(|item| {
        let kind = match &item.kind {
            ItemKind::Function(_) => "fn",
            ItemKind::Struct { .. } => "struct",
            ItemKind::Impl { .. } => "impl",
            ItemKind::Module(_) => "mod",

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

/// Else a call through one of them could never be followed.
#[test]
fn an_item_in_code_has_its_fields_derives_and_code() {
    let tree = tree_of(
        "fn go() { mod own { #[derive(Clone, a::B)] struct C { d: E, f: G } struct H(u8, I);
         enum J { K { l: M }, N = 1 } mod o { use p::q; async fn r() { s() } } } }",
    );
    let block = block_of_module(&tree);
    let path = |id: PathId| {
        let names: Vec<_> = tree[id].names.iter().map(|name| tree.text(*name)).collect();
        names.join("::")
    };
    let fields = |fields: &[Field]| {
        let fields = fields.iter().map(|field| {
            let TypeRef::Path(ty) = tree[field.ty] else {
                panic!("a path")
            };
            format!("{}: {}", tree.text(field.name), path(ty))
        });
        fields.collect::<Vec<_>>().join(", ")
    };
    let [c, h, j, o] = &block.items[..] else {
        panic!("{:?}", block.items)
    };
    let derives: Vec<_> = c.derives.iter().map(|id| path(*id)).collect();
    assert_eq!(derives, ["Clone", "a::B"]);
    let of = |item: &Item| match &item.kind {
        ItemKind::Struct { fields: all, .. } => fields(all),
        other => panic!("{other:?}"),
    };
    assert_eq!([of(c), of(h)], ["d: E, f: G", "0: u8, 1: I"]);
    let ItemKind::Enum(variants) = &j.kind else {
        panic!("{j:?}")
    };
    let variants = variants.iter().map(|own| {
        let name = tree.text(own.name);
        (name, fields(&own.fields), own.value.is_some())
    });
    let wanted = [("K", "l: M".to_string(), false), ("N", String::new(), true)];
    assert_eq!(variants.collect::<Vec<_>>(), wanted);
    let ItemKind::Module(inside) = o.kind else {
        panic!("{o:?}")
    };
    assert_eq!(tree[inside].imports.len(), 1);
    let [
        Item {
            kind: ItemKind::Function(r),
            ..
        },
    ] = &tree[inside].items[..]
    else {
        panic!("{:?}", tree[inside])
    };
    assert!(r.is_async && r.body.is_some());
    assert_eq!(calls(&tree).len(), 1);
    let is_open = tree.attributes.iter().any(|one| one.is_open);
    assert_eq!((tree.unread.len(), is_open), (0, false));
}

#[test]
fn attributes_that_can_change_code_are_marked() {
    let text =
        "fn go() { #[allow(a)] #[cfg(unix)] #[inline] b; mod c { #[tokio::main] async fn c() {} }
                #[serde(d)] e; match f { #[g] _ => {} } #[rustfmt::skip] let h = 1;
                mod j { #[cfg_attr(i, inline, doc = \"k\")] fn j() {} } #[cfg_attr(i, cfg(k))] l;
                mod m { #[cfg_attr(i, cfg_attr(k, tokio::main))] fn m() {} } #[::clippy::n] o; }";
    let tree = tree_of(text);
    let found = tree.attributes.iter().map(|one| {
        let written = &text[one.place.start as usize..one.place.end as usize];
        assert!(
            written.contains(one.path.trim_start_matches(':')),
            "{one:?}"
        );
        (written, one.is_open)
    });
    let wanted = [
        ("#[allow(a)]", false),
        ("#[cfg(unix)]", false),
        ("#[inline]", false),
        ("#[tokio::main]", true),
        ("#[serde(d)]", true),
        ("#[g]", true),
        ("#[rustfmt::skip]", false),
        ("#[cfg_attr(i, inline, doc = \"k\")]", false),
        ("#[cfg_attr(i, cfg(k))]", true),
        ("#[cfg_attr(i, cfg_attr(k, tokio::main))]", true),
        ("#[::clippy::n]", true),
    ];
    assert_eq!(found.collect::<Vec<_>>(), wanted);
}

/// Another build can have it.
#[test]
fn what_a_cfg_leaves_out_is_noted() {
    let text = "fn go() { #[cfg(windows)] a(); #[cfg(unix)] b();
                #[cfg(target_os = \"none\")] #[cfg(not(debug_assertions))] { #[cfg(windows)] c(); }
                match d { #[cfg(windows)] 1 => {} _ => {} } }";
    let tree = tree_of(text);
    let found = tree.left_out.iter().map(|one| {
        let written = &text[one.place.start as usize..one.place.end as usize];
        (written, one.conditions.join(", ").replace(' ', ""))
    });
    let wanted = [
        ("#[cfg(windows)]", "windows"),
        (
            "#[cfg(target_os = \"none\")]",
            "target_os=\"none\",not(debug_assertions)",
        ),
        ("#[cfg(windows)]", "windows"),
    ];
    let wanted = wanted.map(|(written, conditions)| (written, conditions.to_string()));
    assert_eq!(found.collect::<Vec<_>>(), wanted);
}

#[test]
fn the_same_source_gives_the_same_ids() {
    let text = "fn go() { let a = f(1); a.g(|b| b + 2) }";
    let (first, again) = (tree_of(text), tree_of(&format!("// moved\n{text}")));
    assert_eq!(first, again);
}

/// The calls with their IDs, as the text of what they call.
fn calls(tree: &Code) -> Vec<(ExprId, &str)> {
    let calls = tree.calls.iter().map(|(id, call)| {
        let Expr::Path(path) = &tree[call.callee] else {
            panic!("not a name")
        };
        (id.expr(), tree.text(tree[*path].names[0]))
    });
    calls.collect()
}

#[test]
fn a_changed_call_does_not_keep_its_id() {
    let old = tree_of("fn go() { a(); send(blah); b() }");
    let new = tree_of("fn go() { a(); receive(blah); b() }");
    let [(a, _), (send, "send"), (b, _)] = calls(&old)[..] else {
        panic!("{:?}", calls(&old))
    };
    assert!(matches!(old[send], Expr::Call(_)));
    assert_eq!(new.get(send), None);
    // Nor what it calls, nor what it is in
    let Expr::Call(call) = old[send] else {
        panic!("a call")
    };
    assert_eq!(new.get(call), None);
    assert_eq!(new.get(old[call].callee), None);
    let Root::Code(root) = old.root else {
        panic!("{:?}", old.root)
    };
    assert_eq!(new.get(root), None);
    assert_eq!([new.get(a), new.get(b)], [old.get(a), old.get(b)]);
}

#[test]
fn equal_calls_have_different_ids() {
    let two = tree_of("fn go() { send(1); send(1); }");
    let [(first, _), (second, _)] = calls(&two)[..] else {
        panic!("{:?}", calls(&two))
    };
    assert_ne!(first, second);
    // The one that stays is the first now. So facts of a body are only replaced together
    let one = tree_of("fn go() { send(1); }");
    assert_eq!(calls(&one), [(first, "send")]);
    assert_eq!(one.get(second), None);
}

/// Else it would be some other expression, without a word.
#[test]
fn an_id_means_nothing_in_the_code_of_another_owner() {
    let output = parse_in("2021", "fn first() { send(1) }\nfn second() { send(1) }");
    let all = trees(&output);
    let [first, second] = all[..] else {
        panic!("{} trees", all.len())
    };
    for (id, _) in first.exprs.iter() {
        assert_eq!(second.get(id), None);
    }
    let (id, _) = calls(first)[0];
    let look_up = std::panic::AssertUnwindSafe(|| second.whole(id));
    let panic = std::panic::catch_unwind(look_up).expect_err("refused");
    let message = panic.downcast::<String>().expect("a message");
    let wanted = format!("{id:?} is not in the code of {:?}", second.owner);
    assert_eq!(*message, wanted);
}

/// Each pair would be the same tree if something were left out.
#[test]
fn all_that_is_written_is_in_the_ids() {
    let root = |code: &str| match tree_of(&format!("fn go() {{ {code} }}")).root {
        Root::Code(id) => id,
        other => panic!("{other:?}"),
    };
    for (one, other) in [
        ("a && b", "a || b"),
        ("a + b", "a - b"),
        ("a += b", "a + b"),
        ("a < b", "a <= b"),
        ("(a - b) - c", "a - (b - c)"),
        ("1u8", "1u16"),
        ("1.0", "1.5"),
        ("\"a\"", "\"b\""),
        ("b\"a\"", "b\"b\""),
        ("c\"a\"", "c\"b\""),
        ("'a'", "'b'"),
        ("b'a'", "b'b'"),
        ("m!(a)", "m!(b)"),
        ("m!(a)", "n!(a)"),
        ("match a { 1..2 => {} }", "match a { 1..=2 => {} }"),
        ("match a { b => {} }", "match a { ref b => {} }"),
        ("match a { m!(b) => {} }", "match a { m!(c) => {} }"),
        ("a..b", "a..=b"),
        ("&a", "&mut a"),
        ("&raw const a", "&raw mut a"),
        ("a", "a;"),
        ("|a| b", "move |a| b"),
        ("unsafe { a }", "{ a }"),
        ("a as u8", "a as i8"),
        ("a::<u8>()", "a::<u16>()"),
        ("a::<[u8; 1]>()", "a::<[u8; 2]>()"),
        ("<A as B>::c()", "<A>::B::c()"),
        ("::a::b()", "a::b()"),
        ("a.b", "a.c"),
        ("a.b", "a.b()"),
        ("A { b: 1 }", "A { c: 1 }"),
        ("use a::b;", "use a::c;"),
        ("use a::b;", "use a::b as _;"),
        (
            "mod a { struct A { b: u8 } }",
            "mod a { struct A { c: u8 } }",
        ),
        ("mod a { fn a() {} }", "mod a { async fn a() {} }"),
        ("mod a { fn b() {} }", "mod a { fn c() {} }"),
        (
            "macro_rules! a { () => { b(1) } }",
            "macro_rules! a { () => { b(2) } }",
        ),
    ] {
        assert_ne!(root(one), root(other), "{one} | {other}");
        assert_eq!(root(one), root(&format!(" /* c */ {one}")), "{one}");
    }
}

/// Files are read in parallel, and after an edit the whole package is read again.
#[test]
fn ids_do_not_depend_on_other_code_or_on_threads() {
    let file = |at: usize| {
        format!(
            "pub fn f(a: u8) {{ let b = a + {at}; g(|c| b.h(c)) }}\npub const C: u8 = 1 + {at};\n"
        )
    };
    let dir = tempfile::tempdir().expect("temporary folder");
    let src = dir.path().join("src");
    std::fs::create_dir(&src).expect("folder");
    let manifest = "[package]\nname = \"names\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    let modules: String = (0..20).map(|at| format!("mod m{at};\n")).collect();
    std::fs::write(src.join("lib.rs"), modules).expect("source file");
    let write = |at: usize, text: String| {
        std::fs::write(src.join(format!("m{at}.rs")), text).expect("source file")
    };
    (0..20).for_each(|at| write(at, file(at)));
    let read = |threads: usize| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
        let pool = pool.build().expect("threads");
        let output = pool.install(|| syn_parser::try_run_phases_and_merge(dir.path()));
        let output = output.expect("the package parses");
        let trees = trees(&output).into_iter();
        let trees = trees.map(|tree| (tree.owner, tree.clone()));
        trees.collect::<std::collections::BTreeMap<_, _>>()
    };
    let first = read(1);
    assert_eq!(first.len(), 40);
    assert_eq!(read(8), first);

    // Another function above it in one file, and another body in a second one
    write(3, format!("fn new() {{ 1; 2; 3 }}\n{}", file(3)));
    write(4, file(4).replace("a + 4", "a * (4 + 4)"));
    let edited = read(8);
    let changed = first
        .iter()
        .filter(|(owner, tree)| edited.get(owner) != Some(tree));
    assert_eq!(changed.count(), 1);

    (3..5).for_each(|at| write(at, file(at)));
    assert_eq!(read(8), first);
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
    let (block, _) = tree.blocks.iter().next().expect("a block");

    assert_eq!(at(tree.place_of(block)), "}");
}

/// It does nothing: no part of the code is unread, which would leave open what the whole package has.
#[test]
fn a_semicolon_alone_is_no_statement() {
    use StatementEnd::{Block, Semicolon, Value};
    for (code, wanted) in [
        ("fn go() { ; }", &[][..]),
        ("fn go() { ;;; run(); ; }", &[Semicolon]),
        ("fn go() -> u8 { ; run(); ;; 1 }", &[Semicolon, Value]),
        ("fn go() { struct Lamp; ; if on { } ;; }", &[Semicolon]),
        (
            "fn go() { if on { } struct Lamp; ; run() }",
            &[Block, Value],
        ),
    ] {
        let tree = tree_of(code);
        assert!(tree.unread.is_empty(), "{code}");
        let Root::Code(root) = tree.root else {
            panic!("{code}")
        };
        let Expr::Block(_, block) = tree[root] else {
            panic!("{code}")
        };
        let ends = tree[block].statements.iter().map(|one| match one {
            Statement::Expr { end, .. } => *end,
            other => panic!("{other:?}"),
        });
        assert_eq!(ends.collect::<Vec<_>>(), wanted, "{code}");
    }
}
