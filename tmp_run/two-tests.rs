
/// What goes into a call that nobody knows can be decided by it, also as a part of another type.
#[test]
fn a_number_in_a_call_that_is_not_known_has_no_default() {
    let text = "\
struct Own<T>(T);
trait Give<T> { fn give(&self, by: T); }
fn wrap<T>(t: T) -> Own<T> { Own(t) }
fn go(all: other::List, own: &dyn Fn()) {
    let a = (true, 10);
    all.push(a);
    let b = Own((11, 'b'));
    all.push(b);
    let c = [12];
    all.push(c);
    let d = 13;
    let e = all.map(|| { let f = (d, 14); f });
    let g = || (15, 'g');
    all.push(g);
    all.at = wrap(16);
    let h = Own(17);
    all.push(&h);
    let i = 18;
    all.push(wrap((i, i)));
    let j = (19, 20);
    all.push(j.0);
    let k: (other::Name, _) = other::pair((21, 22));
}";
    let output = parse_in("2021", text);
    for number in (10..=22).filter(|number| *number != 20) {
        for ty in types_of(&output, text, &number.to_string()) {
            assert!(ty.starts_with("? ") || ty.contains('_'), "{number}: {ty}");
        }
    }
    assert_eq!(types_of(&output, text, "20"), ["i32"]);
}

/// `(a, b) = value` is `let (x, y) = value; a = x; b = y;` (`lower_expr_assign`, `rustc_ast_lowering/src/expr.rs`).
#[test]
fn what_an_assignment_takes_apart_is_not_what_the_value_has_to_be() {
    let text = "\
struct Pair<T>(T, u16);
struct Named<T> { a: T, b: u8 }
fn wrap<T>(t: T) -> Option<T> { Some(t) }
fn go(s: String) {
    let (mut a, mut b) = (\"\", 0u16);
    (a, b) = (&s, 1);
    [a, _] = [&s, &s];
    Pair(a, b) = Pair(&s, 2);
    Named { a, .. } = Named { a: &s, b: 3 };
    (.., (a, _), b) = ('c', (&s, 4), 5);
    (a, _) = (wrap(&s).unwrap(), 6);
    _ = 7;
    a = &s;
}";
    let expected = [
        ("go", "(&s, 1)", "(&String, u16)"),
        ("go", "[&s, &s]", "[&String; 2]"),
        ("go", "Pair(&s, 2)", "Pair<&String>"),
        ("go", "Named { a: &s, b: 3 }", "Named<&String>"),
        ("go", "('c', (&s, 4), 5)", "(char, (&String, i32), u16)"),
        ("go", "6", "i32"),
        ("go", "7", "i32"),
    ];
    check_types(text, &expected);
}
