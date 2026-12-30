// Put at the end of a procedural macro package by `instrument --standin`: answers each call from a table of recorded calls.
// It computes nothing, and a call that is not in the table ends the build. `GEN_TABLE` is the folder of the tables.
#[allow(warnings)]
mod __gen_record {
    extern crate proc_macro as pm;
    use pm::{Delimiter, Group, Ident, Literal, Punct, Spacing, Span, TokenStream, TokenTree};
    use std::{fmt::Write as _, hash::{DefaultHasher, Hash, Hasher}, str::FromStr};
    /// The input as text (the key), and each token with its place, brackets counted twice.
    fn flat(ts: TokenStream, key: &mut String, all: &mut Vec<(Option<TokenTree>, Span)>) {
        for t in ts {
            match t.clone() {
                TokenTree::Group(g) => {
                    let (o, c) = match g.delimiter() { Delimiter::Parenthesis => ("(", ")"), Delimiter::Brace => ("{", "}"), Delimiter::Bracket => ("[", "]"), Delimiter::None => ("<", ">") };
                    let seen = o != "<"; // invisible brackets come and go inside rustc
                    if seen { let _ = writeln!(key, "{o}"); all.push((Some(t), g.span_open())); }
                    flat(g.stream(), key, all);
                    if seen { let _ = writeln!(key, "{c}"); all.push((None, g.span_close())); }
                }
                TokenTree::Ident(i) => { let _ = writeln!(key, "i{i}"); all.push((Some(t), i.span())); }
                TokenTree::Punct(p) => { let _ = writeln!(key, "p{}{}", p.as_char(), if p.spacing() == Spacing::Joint { "+" } else { "" }); all.push((Some(t), p.span())); }
                TokenTree::Literal(l) => { let _ = writeln!(key, "l{}", literal(&l.to_string())); all.push((Some(t), l.span())); }
            }
        }
    }
    // LITERAL
    fn unescape(s: &str) -> String {
        let mut out = String::new(); let mut c = s.chars();
        while let Some(x) = c.next() { if x == '\\' { out.push(match c.next().unwrap() { 'n' => '\n', 't' => '\t', y => y }) } else { out.push(x) } }
        out
    }
    fn build<'a>(lines: &mut impl Iterator<Item = &'a str>, all: &[(Option<TokenTree>, Span)]) -> TokenStream {
        let mut out = TokenStream::new();
        while let Some(line) = lines.next() {
            let p: Vec<&str> = line.split('\t').collect();
            if matches!(p[0], ")" | "}" | "]" | ">") { return out }
            // p[2]: `=n` this very token of the input, or place and hygiene: `c` call, `m` mixed, or a token of the input.
            if let Some(n) = p[2].strip_prefix('=') { out.extend([all[n.parse::<usize>().unwrap()].0.clone().unwrap()]); continue }
            let (at, name) = p[2].split_once(' ').unwrap();
            let span = |s: &str| match s { "c" => Span::call_site(), "m" => Span::mixed_site(), n => all[n.parse::<usize>().unwrap()].1 };
            let span = span(name).located_at(span(at));
            let mut t: TokenTree = match p[0] {
                "i" => match p[1].strip_prefix("r#") { Some(r) => Ident::new_raw(r, span), None => Ident::new(p[1], span) }.into(),
                "p" => Punct::new(p[1].chars().next().unwrap(), if p[1].len() > 1 { Spacing::Joint } else { Spacing::Alone }).into(),
                "l" => Literal::from_str(&unescape(p[1])).unwrap().into(),
                g => { let inner = build(lines, all); Group::new(match g { "(" => Delimiter::Parenthesis, "{" => Delimiter::Brace, "[" => Delimiter::Bracket, _ => Delimiter::None }, inner).into() }
            };
            t.set_span(span);
            out.extend([t]);
        }
        out
    }
    pub fn answer(pkg: &str, name: &str, inputs: &[TokenStream]) -> TokenStream {
        let var = |k: &str| std::env::var(k).unwrap_or_default();
        let mut key = format!("{pkg} {name}\n{}\n", var("CARGO_MANIFEST_DIR"));
        let mut all = vec![];
        for a in inputs { flat(a.clone(), &mut key, &mut all); key.push_str("|\n"); }
        let mut h = DefaultHasher::new(); key.hash(&mut h);
        let file = format!("{}/{:016x}", var("GEN_TABLE"), h.finish());
        match std::fs::read_to_string(&file) {
            Ok(t) if t.starts_with(&key) && t[key.len()..].starts_with("OUT\n") => build(&mut t[key.len() + 4..].lines(), &all),
            _ => { let _ = std::fs::write(format!("{}/miss-{:016x}", std::env::temp_dir().display(), h.finish()), &key); eprintln!("NO RECORD {pkg} {name} in {}", var("CARGO_MANIFEST_DIR")); TokenStream::from_str(&format!("compile_error!(\"no checked record of this call of {pkg} {name}\");")).unwrap() }
        }
    }
}
