// Put at the end of a procedural macro package by `instrument`: writes each call's input and output to a file.
// Only `proc_macro` and `std`. One line for each token: kind, text, place (`#hygiene bytes(from..to)`).
#[allow(warnings)]
mod __gen_record {
    extern crate proc_macro as pm;
    use pm::{Delimiter, Spacing, TokenStream, TokenTree};
    use std::fmt::Write as _;
    use std::io::Write as _;
    fn put(out: &mut String, ts: TokenStream) {
        for t in ts {
            match t {
                TokenTree::Group(g) => {
                    let (o, c) = match g.delimiter() { Delimiter::Parenthesis => ("(", ")"), Delimiter::Brace => ("{", "}"), Delimiter::Bracket => ("[", "]"), Delimiter::None => ("<", ">") };
                    let _ = writeln!(out, "{}\t\t{:?}", o, g.span_open());
                    put(out, g.stream());
                    let _ = writeln!(out, "{}\t\t{:?}", c, g.span_close());
                }
                TokenTree::Ident(i) => { let _ = writeln!(out, "i\t{}\t{:?}", i, i.span()); }
                TokenTree::Punct(p) => { let _ = writeln!(out, "p\t{}{}\t{:?}", p.as_char(), if p.spacing() == Spacing::Joint { "+" } else { "" }, p.span()); }
                TokenTree::Literal(l) => { let _ = writeln!(out, "l\t{}\t{:?}", l.to_string().replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t"), l.span()); }
            }
        }
    }
    thread_local!(static AGAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    /// The tokens as text, without spacing and invisible brackets.
    fn bare(ts: TokenStream, out: &mut Vec<String>) {
        for t in ts { match t {
            TokenTree::Group(g) => { let d = match g.delimiter() { Delimiter::Parenthesis => ("(", ")"), Delimiter::Brace => ("{", "}"), Delimiter::Bracket => ("[", "]"), Delimiter::None => ("", "") }; if d.0 != "" { out.push(d.0.into()) } bare(g.stream(), out); if d.0 != "" { out.push(d.1.into()) } }
            TokenTree::Punct(p) => out.push(p.as_char().into()),
            t => out.push(t.to_string()),
        } }
    }
    pub fn rec(pkg: &str, name: &str, inputs: &[TokenStream], f: impl FnOnce() -> TokenStream, again: &dyn Fn(&[TokenStream]) -> TokenStream) -> TokenStream {
        if AGAIN.get() { return f() }
        if let Ok(dir) = std::env::var("GEN_FALLBACK") {
            let result = f();
            FORCE_ON;
            AGAIN.set(true);
            let second = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| again(inputs)));
            AGAIN.set(false);
            FORCE_OFF;
            let (mut a, mut b) = (vec![], vec![]);
            bare(result.clone(), &mut a);
            let word = match second { Err(_) => "panic", Ok(s) => { bare(s, &mut b); if a == b { "same" } else { "different" } } };
            let i = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            let part = |v: &[String]| v.iter().skip(i.saturating_sub(4)).take(12).cloned().collect::<Vec<_>>().join(" ").replace('\n', "\\n");
            let line = if word == "same" { format!("{pkg}\t{name}\t{word}\n") } else { format!("{pkg}\t{name}\t{word}\t{}\t{}\n", part(&a), part(&b)) };
            std::fs::OpenOptions::new().create(true).append(true).open(format!("{dir}/{}", std::process::id())).unwrap().write_all(line.as_bytes()).unwrap();
            return result;
        }
        let Ok(dir) = std::env::var("GEN_LOG") else { return f() };
        let start = std::time::Instant::now();
        let result = f();
        let us = start.elapsed().as_micros();
        let var = |k: &str| std::env::var(k).unwrap_or_default();
        let mut out = format!("CALL\t{}\t{}\t{}\t{}\t{}\t{}\n", pkg, name, var("CARGO_PKG_NAME"), var("CARGO_CRATE_NAME"), us, var("CARGO_MANIFEST_DIR"));
        for a in inputs { out.push_str("ARG\n"); put(&mut out, a.clone()); }
        out.push_str(&format!("SITE\t{:?}\t{:?}\n", pm::Span::call_site(), pm::Span::mixed_site())); out.push_str("OUT\n"); put(&mut out, result.clone()); out.push_str("END\n");
        let path = format!("{}/{}-{}-{}.log", dir, var("CARGO_PKG_NAME"), var("CARGO_CRATE_NAME"), std::process::id());
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
        file.write_all(out.as_bytes()).unwrap();
        result
    }
}
