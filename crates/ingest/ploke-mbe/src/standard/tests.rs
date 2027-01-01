use super::*;

/// The macro as `package` gives it to code of the present edition.
fn found(package: StandardCrate, name: &str) -> StandardMacro {
    StandardMacro::find(package, name, Edition::E2024).expect("the macro is known")
}

/// Every word that a call makes with its context. The macro's own words get context 1.
fn words(package: StandardCrate, name: &str, argument: &str) -> Vec<(String, u32)> {
    let made = made(package, name, argument);
    let words = (0..made.len()).filter(|at| made.is_name(*at));
    words
        .map(|at| {
            (
                made.text_of(at).to_string(),
                made.get(at).expect("it is there").context.0,
            )
        })
        .collect()
}

fn made(package: StandardCrate, name: &str, argument: &str) -> Tokens {
    let argument = Tokens::made(argument).expect("the argument is Rust");
    let mut fresh = |_| Context(1);
    match found(package, name) {
        StandardMacro::Rules(found) => {
            let made = found
                .rules
                .expand_in(&argument, found.package.index(), &mut fresh);
            made.expect("a rule fits")
        }
        StandardMacro::Builtin(builtin) => {
            let is_format = |call: &Tokens| plain(call).contains("format_args!");
            match builtin.expand(&argument, &mut (|_: &Tokens| None, is_format), &mut fresh) {
                Ok(Built::Tokens(made)) => made,
                other => panic!("{name} made {other:?}"),
            }
        }
    }
}

fn plain(tokens: &Tokens) -> String {
    tokens.text().split_whitespace().collect()
}

#[test]
fn every_rule_of_the_table_is_found_under_its_name() {
    let core = [
        "assert_eq",
        "assert_ne",
        "debug_assert",
        "matches",
        "write",
        "writeln",
        "todo",
        "unimplemented",
        "ready",
        "pin",
    ];
    for name in core {
        assert!(
            matches!(found(StandardCrate::Core, name), StandardMacro::Rules(_)),
            "{name}"
        );
    }
    for name in ["vec", "format"] {
        assert!(
            StandardMacro::find(StandardCrate::Core, name, Edition::E2024).is_none(),
            "{name}"
        );
        assert!(
            matches!(found(StandardCrate::Alloc, name), StandardMacro::Rules(_)),
            "{name}"
        );
        assert!(
            matches!(found(StandardCrate::Std, name), StandardMacro::Rules(_)),
            "{name}"
        );
    }
    assert!(StandardMacro::find(StandardCrate::Alloc, "println", Edition::E2024).is_none());
    for hidden in [
        "arguments",
        "first",
        "std_panic_2015",
        "asm",
        "no_such_macro",
    ] {
        assert!(
            StandardMacro::find(StandardCrate::Std, hidden, Edition::E2024).is_none(),
            "{hidden}"
        );
    }
}

#[test]
fn panic_means_that_of_the_edition() {
    let shown = |package, edition| match StandardMacro::find(package, "panic", edition) {
        Some(StandardMacro::Rules(found)) => (found.package, found.rules.len()),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        shown(StandardCrate::Std, Edition::E2018),
        (StandardCrate::Std, 4)
    );
    assert_eq!(
        shown(StandardCrate::Core, Edition::E2018),
        (StandardCrate::Core, 5)
    );
    assert_eq!(
        shown(StandardCrate::Std, Edition::E2021),
        (StandardCrate::Core, 3)
    );
}

#[test]
fn words_of_the_macro_and_of_the_call_are_told_apart() {
    let words = words(StandardCrate::Core, "assert_eq", "left_val, 1");
    let named: Vec<_> = words
        .iter()
        .filter(|(word, _)| word == "left_val")
        .collect();
    let own = named.iter().filter(|(_, context)| *context == 1).count();
    // The one of the call stands once, and is not the `left_val` that the macro binds
    assert_eq!((named.len() - own, own), (1, 3), "{words:?}");
}

#[test]
fn a_format_text_says_what_runs() {
    let made_text = |argument| plain(&made(StandardCrate::Core, "format_args", argument));
    assert_eq!(
        made_text(r#""{}{:?}", a, b.c"#),
        r#"crate::fmt::Arguments::new(b"{}{:?}",&[crate::fmt::rt::Argument::new_display(&(a)),crate::fmt::rt::Argument::new_debug(&(b.c))])"#
    );
    assert_eq!(
        made_text(r#""plain""#),
        r#"crate::fmt::Arguments::from_str("plain")"#
    );
    // Used twice, and evaluated once
    let twice = made_text(r#""{0} {0:?}", f()"#);
    assert_eq!(twice.matches("f()").count(), 1, "{twice}");
    assert_eq!(twice.matches("new_display").count(), 1, "{twice}");
    assert_eq!(twice.matches("new_debug").count(), 1, "{twice}");
}

/// As `rustc_ast_lowering/src/format.rs` does: `flatten_format_args` and `inline_literals`.
#[test]
fn what_is_known_becomes_a_part_of_the_text() {
    let runs = |argument| {
        let made = plain(&made(StandardCrate::Core, "format_args", argument));
        let how = made.split("Argument::").skip(1);
        let how = how.map(|one| one.split(')').next().unwrap_or_default().to_string());
        how.collect::<Vec<_>>()
    };
    for text in [
        r#""{}", "text""#,
        r#""{} {}", &("text"), 5u8"#,
        r#""error: {}", $crate::format_args!("text")"#,
        r#""error: {}", format_args!("{}", format_args!("text {}", 1))"#,
    ] {
        let argument = text.replace("$crate", "crate");
        let made = plain(&made(StandardCrate::Core, "format_args", &argument));
        let start = "crate::fmt::Arguments::from_str_nonconst(";
        assert_eq!(made.starts_with(start), true, "{text}: {made}");
    }
    assert_eq!(
        runs(r#""{} {} {}", a, format_args!("{:?}", b), d"#),
        ["new_display(&(a", "new_debug(&(b", "new_display(&(d"]
    );
    assert_eq!(
        runs(r#""{} {} {}", a, format_args!("{c:?} {}", 7, c = b), d"#),
        ["new_display(&(a", "new_debug(&(b", "new_display(&(d"]
    );
    // A literal that is not written with `{}` alone, one that does not fit, and a call that is used twice stay.
    for text in [
        r#""{:>5}", "text""#,
        r#""{:?}", "text""#,
        r#""{}", 300u8"#,
        r#""{}", 1.5"#,
        r#""{0} {0}", format_args!("text")"#,
    ] {
        let made = plain(&made(StandardCrate::Core, "format_args", text));
        assert_eq!(made.contains("Arguments::new("), true, "{text}: {made}");
    }
}

#[test]
fn a_captured_name_belongs_to_who_wrote_the_text() {
    let words = words(StandardCrate::Core, "format_args", r#""{x} {y}", y = 2"#);
    assert!(words.contains(&("x".to_string(), 0)), "{words:?}");
    assert!(!words.iter().any(|(word, _)| word == "y"), "{words:?}");
}

#[test]
fn a_wrong_call_of_format_args_is_an_error() {
    for argument in ["", "x", r#""{}""#, r#""{1}", a"#, r#""{:y}", a"#] {
        let argument = Tokens::made(argument).expect("the argument is Rust");
        let mut inner = (|_: &Tokens| None, |_: &Tokens| false);
        let made = Builtin::FormatArgs.expand(&argument, &mut inner, &mut |context| context);
        assert!(made.is_err(), "{made:?}");
    }
}

#[test]
fn concat_joins_what_is_known() {
    let text = |argument: &str| {
        let argument = Tokens::made(argument).expect("the argument is Rust");
        let text = |call: &Tokens| (plain(call) == "known!()").then(|| "k".to_string());
        let mut inner = (text, |_: &Tokens| false);
        let made = Builtin::Concat.expand(&argument, &mut inner, &mut |context| context);
        made.expect("all parts are texts")
    };
    let known = text(r#""a", 1, 'b', -2.5, true, known!(),"#);
    assert_eq!(
        known,
        Built::Tokens(Tokens::made(r#""a1b-2.5truek""#).expect("a text"))
    );
    assert_eq!(text(r#""a", line!()"#), Built::Value(BuiltValue::Text));
}
