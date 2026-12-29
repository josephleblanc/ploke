//! Reading the rules of `macro_rules!`.

use ploke_mbe::{
    CrateName, DeclarativeMacro, Edition, FragmentKind, MatchOp, MbeError, Piece, Repeat,
    RepeatCount, Rule, RuleFault, RuleKind, TemplateOp,
};

fn read_in(edition: Edition, body: &str) -> Vec<Rule> {
    let piece = Piece::lex(body, 0).expect("tokens");
    let read =
        DeclarativeMacro::read("m", piece.tokens(), edition, &CrateName::home()).expect("rules");
    assert_eq!(&*read.name, "m");
    read.rules
}

fn read(body: &str) -> Vec<Rule> {
    read_in(Edition::E2021, body)
}

fn repeat<Op>(repeat: &Repeat<Op>, show: fn(&[Op]) -> String) -> String {
    let separator = repeat.separator.as_ref().map(ToString::to_string);
    let count = match repeat.count {
        RepeatCount::ZeroOrMore => "*",
        RepeatCount::OneOrMore => "+",
        RepeatCount::ZeroOrOne => "?",
    };
    let ops = show(&repeat.ops);
    format!("$({ops}){}{count}", separator.unwrap_or_default())
}

/// Each operation once more as text, with spaces between them.
fn matcher(ops: &[MatchOp]) -> String {
    let show = |op: &MatchOp| match op {
        MatchOp::Token(lexeme) => lexeme.to_string(),
        MatchOp::Group(group) => format!(
            "{} {} {}",
            group.open.kind().expect("visible"),
            matcher(&group.ops),
            group.close.kind().expect("visible")
        ),
        MatchOp::Repeat(inner) => repeat(inner, matcher),
        MatchOp::Fragment { name, kind, .. } => format!("${name}:{kind:?}"),
    };
    ops.iter().map(show).collect::<Vec<_>>().join(" ")
}

fn template(ops: &[TemplateOp]) -> String {
    let show = |op: &TemplateOp| match op {
        TemplateOp::Token(token) => token.kind().expect("visible").to_string(),
        TemplateOp::Group(group) => format!(
            "{} {} {}",
            group.open.kind().expect("visible"),
            template(&group.ops),
            group.close.kind().expect("visible")
        ),
        TemplateOp::Repeat(inner) => repeat(inner, template),
        TemplateOp::Variable { name, .. } => format!("${name}"),
        TemplateOp::Expression { value, .. } => format!("{value:?}"),
    };
    ops.iter().map(show).collect::<Vec<_>>().join(" ")
}

fn both(rule: &Rule) -> (String, String) {
    match rule {
        Rule::Readable {
            kind: RuleKind::Bang,
            matcher: input,
            transcriber,
        } => (matcher(input.ops()), template(transcriber)),
        other => panic!("not a plain rule: {other:?}"),
    }
}

/// The fault of a rule with this pattern, and the text from its place on.
fn fault(body: &str) -> (RuleFault, &str) {
    let piece = Piece::lex(body, 0).expect("tokens");
    let read = DeclarativeMacro::read("m", piece.tokens(), Edition::E2021, &CrateName::home())
        .expect("rules");
    let Rule::Unreadable(error) = &read.rules[0] else {
        panic!("readable: {:?}", read.rules[0]);
    };
    let origin = error.at.origin().expect("a written token");
    let place = piece.bytes(origin).expect("from this piece").start;
    (error.fault.clone(), &body[place..])
}

#[test]
fn a_rule_with_everything() {
    let rules = read(
        "($(#[$a:meta])* $v:vis fn $name:ident; $($x:expr),+ $(,)?) => {
            $(#[$a])* $v fn $name() { $crate::run($($x),+) }
        };
        [] => ()",
    );
    let [first, second] = &rules[..] else {
        panic!("two rules");
    };
    assert_eq!(
        both(first),
        (
            "$(# [ $a:Meta ])* $v:Vis fn $name:Ident ; $($x:Expr2021),+ $(,)?".to_owned(),
            "$(# [ $a ])* $v fn $name (  ) { $crate : : run ( $($x),+ ) }".to_owned(),
        )
    );
    assert_eq!(both(second), (String::new(), String::new()));
}

#[test]
fn operators_are_one_token_in_a_pattern() {
    let pattern = |body: &str| both(&read(body)[0]).0;
    assert_eq!(pattern("($($a:ty)=>*) => {}"), "$($a:Ty)=>*");
    assert_eq!(pattern("($($a:tt)::+) => {}"), "$($a:Tt)::+");
    assert_eq!(pattern("($($a:tt)&&*) => {}"), "$($a:Tt)&&*");
    assert_eq!(pattern("($($a:tt)..=*) => {}"), "$($a:Tt)..=*");
    assert_eq!(pattern("($($a:tt)and+) => {}"), "$($a:Tt)and+");
    assert_eq!(
        pattern("(a <<= b => c :: d : : e) => {}"),
        "a <<= b => c :: d : : e"
    );
    assert_eq!(pattern("(<-- ===) => {}"), "<- - == =");
    // rustc reads `+=` here, so the `+` is no count.
    let (found, place) = fault("($($a:tt)+= b) => {}");
    assert_eq!((found, place), (RuleFault::NoCount, "b) => {}"));
}

#[test]
fn kinds_follow_the_edition() {
    let kinds = |edition| both(&read_in(edition, "($e:expr, $p:pat) => {}")[0]).0;
    assert_eq!(kinds(Edition::E2015), "$e:Expr2021 , $p:PatParam");
    assert_eq!(kinds(Edition::E2018), "$e:Expr2021 , $p:PatParam");
    assert_eq!(kinds(Edition::E2021), "$e:Expr2021 , $p:Pat");
    assert_eq!(kinds(Edition::E2024), "$e:Expr , $p:Pat");
}

#[test]
fn every_kind_of_fragment() {
    let names = [
        ("block", FragmentKind::Block),
        ("expr_2021", FragmentKind::Expr2021),
        ("guard", FragmentKind::Guard),
        ("ident", FragmentKind::Ident),
        ("item", FragmentKind::Item),
        ("lifetime", FragmentKind::Lifetime),
        ("literal", FragmentKind::Literal),
        ("meta", FragmentKind::Meta),
        ("pat_param", FragmentKind::PatParam),
        ("path", FragmentKind::Path),
        ("stmt", FragmentKind::Stmt),
        ("tt", FragmentKind::Tt),
        ("ty", FragmentKind::Ty),
        ("vis", FragmentKind::Vis),
    ];
    for (name, kind) in names {
        let rules = read(&format!("($x:{name}) => {{}}"));
        assert_eq!(both(&rules[0]).0, format!("$x:{kind:?}"));
    }
}

#[test]
fn dollars_that_are_no_variable() {
    let (pattern, output) = both(&read("($crate $d:tt $) => { $$d $crate $r#type $ }")[0]);
    assert_eq!(pattern, "$crate $d:Tt $");
    assert_eq!(output, "$ d $crate $type $");
    // What a macro needs to define another: the tokens of a name that the pattern does not have.
    let rules = read("() => { macro_rules! n { ($x:ident) => { $x } } }");
    assert_eq!(
        both(&rules[0]).1,
        "macro_rules ! n { ( $x : ident ) = > { $x } }"
    );
}

#[test]
fn expressions_over_variables() {
    let output = |body: &str| both(&read(&format!("($($x:tt)*) => {{ {body} }}"))[0]).1;
    assert_eq!(output("${count($x)}"), "Count { name: \"x\", depth: 0 }");
    assert_eq!(output("${count($x, 1)}"), "Count { name: \"x\", depth: 1 }");
    assert_eq!(output("${ignore($x)}"), "Ignore { name: \"x\" }");
    assert_eq!(output("${index()}"), "Index { depth: 0 }");
    assert_eq!(output("${len(2)}"), "Len { depth: 2 }");
    assert_eq!(
        output("${concat(a_, $x, \"b\")}"),
        "Concat([Text(\"a_\"), Variable(\"x\"), Text(\"b\")])"
    );
    for wrong in [
        "${count(x)}",
        "${index}",
        "${concat(a)}",
        "${concat(a, 1)}",
        "${concat(a, r#b)}",
        "${other()}",
        "${len() 1}",
    ] {
        let body = format!("() => {{ {wrong} }}");
        assert_eq!(fault(&body).0, RuleFault::BadExpression, "{wrong}");
    }
}

#[test]
fn rules_for_attributes_and_derives() {
    let rules =
        read("attr($a:tt) ($i:item) => {}; unsafe attr() () => {}; derive() ($i:item) => {}");
    let kinds: Vec<_> = rules
        .iter()
        .map(|rule| match rule {
            Rule::Readable { kind, .. } => kind,
            Rule::Unreadable(error) => panic!("{error}"),
        })
        .collect();
    let [
        RuleKind::Attribute { arguments },
        RuleKind::Attribute { arguments: none },
        RuleKind::Derive,
    ] = &kinds[..]
    else {
        panic!("other kinds: {kinds:?}");
    };
    assert_eq!(matcher(arguments.ops()), "$a:Tt");
    assert!(none.ops().is_empty());
}

#[test]
fn an_unreadable_rule_keeps_its_place_among_the_others() {
    let body = "(a) => { 1 }; ($x) => { 2 }; (c) => { 3 };";
    let rules = read(body);
    assert_eq!(rules.len(), 3);
    assert_eq!(both(&rules[0]).1, "1");
    let Rule::Unreadable(error) = &rules[1] else {
        panic!("readable: {:?}", rules[1]);
    };
    assert_eq!(error.to_string(), "`$x` in a pattern has no kind at `$`");
    assert_eq!(both(&rules[2]).1, "3");
}

#[test]
fn each_fault_has_its_reason_and_place() {
    let name = || "x".into();
    let cases = [
        ("a => {}", RuleFault::NoMatcher, "a => {}"),
        ("(a) {}", RuleFault::NoArrow, "{}"),
        ("(a) = > {}", RuleFault::NoArrow, "= > {}"),
        ("(a) => b", RuleFault::NoTranscriber, "b"),
        ("(a) =>", RuleFault::NoTranscriber, ">"),
        ("(a) => {} (b) => {}", RuleFault::NoSemicolon, "(b) => {}"),
        ("; (a) => {}", RuleFault::NoMatcher, "; (a) => {}"),
        ("attr (a) => {}", RuleFault::NoMatcher, "=> {}"),
        ("attr [a] () => {}", RuleFault::NoArguments, "[a] () => {}"),
        (
            "derive(a) () => {}",
            RuleFault::DeriveArguments,
            "a) () => {}",
        ),
        (
            "($x) => {}",
            RuleFault::NoKind { name: name() },
            "$x) => {}",
        ),
        ("($x:) => {}", RuleFault::NoKind { name: name() }, ") => {}"),
        (
            "($x::ty) => {}",
            RuleFault::NoKind { name: name() },
            "$x::ty) => {}",
        ),
        (
            "($x:typ) => {}",
            RuleFault::BadKind {
                name: name(),
                kind: "typ".into(),
            },
            "typ) => {}",
        ),
        (
            "($x:ty $(,$x:ty)*) => {}",
            RuleFault::BoundTwice { name: name() },
            "$x:ty)*) => {}",
        ),
        ("($1) => {}", RuleFault::LoneDollar, "1) => {}"),
        ("($$) => {}", RuleFault::LoneDollar, "$) => {}"),
        ("(${a}) => {}", RuleFault::LoneDollar, "{a}) => {}"),
        ("() => { $1 }", RuleFault::LoneDollar, "1 }"),
        ("($(a)) => {}", RuleFault::NoCount, ") => {}"),
        ("($(a), b) => {}", RuleFault::NoCount, "b) => {}"),
        ("($(a),?) => {}", RuleFault::OptionalSeparator, "?) => {}"),
        ("($()*) => {}", RuleFault::EmptyRepeat, "$()*) => {}"),
        (
            "($($v:vis)*) => {}",
            RuleFault::EmptyRepeat,
            "$($v:vis)*) => {}",
        ),
        (
            "($($(a)?)+) => {}",
            RuleFault::EmptyRepeat,
            "$($(a)?)+) => {}",
        ),
    ];
    for (body, reason, place) in cases {
        assert_eq!(fault(body), (reason, place), "{body}");
    }
}

#[test]
fn a_macro_without_rules() {
    let read = DeclarativeMacro::read("m", &[], Edition::E2021, &CrateName::home());
    assert_eq!(read, Err(MbeError::NoRules { name: "m".into() }));
}

#[test]
fn one_end_of_a_group_is_a_fault() {
    let piece = Piece::lex("(a (b)) => {}; () => {}", 0).expect("tokens");
    // From inside the pattern on: `(b)) => {}; () => {}`
    let read = DeclarativeMacro::read(
        "m",
        &piece.tokens()[2..],
        Edition::E2021,
        &CrateName::home(),
    );
    let rules = read.expect("rules").rules;
    assert!(matches!(&rules[0], Rule::Unreadable(error) if error.fault == RuleFault::NoArrow));
    let read = DeclarativeMacro::read(
        "m",
        &piece.tokens()[..4],
        Edition::E2021,
        &CrateName::home(),
    );
    let rules = read.expect("rules").rules;
    assert!(matches!(&rules[0], Rule::Unreadable(error) if error.fault == RuleFault::Unbalanced));
}
