//! Where in some code something can run.

use syn_parser::parser::bodies::BodyOwnerId;
use syn_parser::parser::code::Expr;
use syn_parser::resolve::type_resolution_v2::bodies::BodyReport;
use syn_parser::resolve::type_resolution_v2::bodies::sites::{Around, SiteKind};

use super::body_macros::parse;
use super::body_names::reports;

/// The sites of the function `go`: the kind, the text there, and what is around.
fn sites(text: &str) -> Vec<String> {
    let output = parse(text);
    let start = text.find("fn go").expect("the function");
    let reports = reports(&output);
    let mut found = Vec::new();
    let is_go = |one: &&BodyReport| matches!(one.owner, BodyOwnerId::Function(_));
    for report in reports.iter().filter(is_go) {
        let sites = report.sites().expect("the walk comes to each part");
        let code = report.code;
        for site in &sites.all {
            let kind = match site.what {
                SiteKind::Name { number, call, .. } => {
                    let kind = if call.is_some() { "call" } else { "name" };
                    let is_known = number.is_some();
                    if is_known {
                        kind.to_string()
                    } else {
                        format!("{kind} without a use")
                    }
                }
                SiteKind::Value(_) => "value".to_string(),
                SiteKind::Method(call) => format!("method {}", code.text(code[call].name)),
                SiteKind::Operator(id) => format!("{:?}", code[id].kind),
                SiteKind::Field(_) => "field".to_string(),
                SiteKind::For(_) => "for".to_string(),
                SiteKind::Macro(_) => "macro".to_string(),
                SiteKind::Derive(_) => "derive".to_string(),
                SiteKind::Unsafe => "unsafe".to_string(),
                SiteKind::GlobImport(..) => "glob".to_string(),
                SiteKind::Attribute(at) => format!("attribute {}", code.attributes[at].path),
                SiteKind::LeftOut(at) => {
                    format!("left out {}", code.left_out[at].conditions.join(", "))
                }
                SiteKind::InOneBuild => "in one build".to_string(),
                SiteKind::Unread => "unread".to_string(),
            };
            let around = match site.around {
                Around {
                    closure: None,
                    is_const: false,
                } => String::new(),
                Around {
                    closure: None,
                    is_const: true,
                } => " const".to_string(),
                Around {
                    closure: Some(id),
                    is_const,
                } => {
                    assert!(matches!(code[id], Expr::Closure(_)));
                    let place = code.whole(id);
                    let place = start + place.start as usize..start + place.end as usize;
                    format!(
                        " in {}{}",
                        &text[place],
                        if is_const { " const" } else { "" }
                    )
                }
            };
            let place = start + site.place.start as usize..start + site.place.end as usize;
            found.push(format!("{kind}: {}{around}", &text[place]));
        }
    }
    found
}

#[test]
fn each_place_where_something_can_run_is_a_site() {
    let found =
        sites("fn go(a: A) { f(a.b)?; a.c(1)[d]; for e in *a { -e; } (a.g)(&[2; H]); a() }");
    let wanted = [
        "Try: ?",
        "call: f",
        "field: b",
        "Index: [",
        "method c: c",
        "name: d",
        "for: for",
        "Deref: *",
        "Neg: -",
        "field: g",
        "value: (a.g)",
        "name: H const",
        "value: a",
    ];
    assert_eq!(found, wanted);
}

#[test]
fn a_site_has_the_innermost_closure_and_whether_the_compiler_runs_it() {
    let text = "fn go() { let b = |c: [u8; G]| c.d(&|| E); const { f() }; async { g().await } }";
    let wanted = [
        "name: G in |c: [u8; G]| c.d(&|| E) const",
        "method d: d in |c: [u8; G]| c.d(&|| E)",
        "name: E in || E",
        "call: f const",
        "Await: await",
        "call: g",
    ];
    assert_eq!(sites(text), wanted);
}

#[test]
fn what_no_expression_shows_is_a_site() {
    let text = "fn go() { unsafe { a() } use other::*; mod own { unsafe fn b() { c() } #[d] struct E; \
                #[derive(H, Clone)] struct F([u8; g()]); } }";
    let wanted = [
        "glob: }",
        "unsafe: {",
        "call: c",
        "derive: H",
        "derive: Clone",
        "call: g const",
        "unsafe: unsafe { a() }",
        "call: a",
        "attribute d: #[d]",
        "attribute derive: #[derive(H, Clone)]",
    ];
    assert_eq!(sites(text), wanted);
}

/// An arm of `cfg_select!` has the conditions of those before it.
#[test]
fn what_a_cfg_leaves_out_is_a_site() {
    let text = "fn go() { || { #[cfg(windows)] b() };
                cfg_select! { windows => { c() } unix => { d() } _ => { e() } } }";
    let select = "cfg_select! { windows => { c() } unix => { d() } _ => { e() } }";
    let wanted = [
        "call: d".to_string(),
        "attribute cfg: #[cfg(windows)] in || { #[cfg(windows)] b() }".to_string(),
        "left out windows: #[cfg(windows)] in || { #[cfg(windows)] b() }".to_string(),
        format!("left out windows: {select}"),
        format!("left out not(windows), not(unix): {select}"),
    ];
    assert_eq!(sites(text), wanted);
}

/// What a macro makes twice is there twice. What has only a place counts for each closure there.
#[test]
fn made_code_has_its_sites() {
    let text = "\
macro_rules! two { ($a:expr) => { (|| $a.b(), || $a) } }
fn go() { two!({ #[f] c() }); other!(d()) }";
    let made = "in two!({ #[f] c() })";
    let twice = |site: &str| vec![format!("{site} {made}"); 2];
    let wanted = [
        vec![format!("method b: two!({{ #[f] c() }}) {made}")],
        twice("call: c"),
        vec!["macro: other!(d())".to_string()],
        twice("attribute f: #[f]"),
        twice("attribute f: #[f]"),
    ];
    assert_eq!(sites(text), wanted.concat());
}

/// Such a type has no trait that would lead to it.
#[test]
fn types_with_only_a_lifetime_are_visited() {
    let text = "fn go() { mod own {
            trait Inner { fn id(&self) where Self: 'static; }
            fn other<T>(_: T) where T: 'static, [T; { 1 + 2 }]: ?Sized {}
        } }";
    assert_eq!(sites(text), ["Math(Add): + const"]);
}
