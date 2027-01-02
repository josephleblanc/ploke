// Put at the end of the root file of a package with procedural macros, in the build of `cargo xtask record-macros`: writes down
// what goes into each call and what comes out. This file is never compiled as a part of `xtask`.
//
// A line for each token: `i name`, `l literal`, `p sign`, `j sign` if the next one follows without a space, and brackets, with
// `<` and `>` for a group without them. In the output, whose word it is stands before that: `=3` for the span of the token
// with this number in the input, `c` and `m` for call site and mixed site, `~3` if only the context is that of token 3, and
// `?` if it fits none. `RecordedCall::read` in `ploke-mbe` reads it.
#[allow(warnings)]
mod __ploke_recorder {
    extern crate proc_macro as rustc;
    extern crate std;
    // `self`: edition 2015 looks for the name at the root.
    use self::rustc::{Delimiter, Spacing, Span, TokenStream, TokenTree};
    use std::borrow::ToOwned;
    use std::collections::HashMap;
    use std::format;
    use std::io::Write;
    use std::string::{String, ToString};
    use std::vec::Vec;

    /// Brackets count twice.
    fn flat(stream: TokenStream, all: &mut Vec<(String, Span)>) {
        for tree in stream {
            match tree {
                TokenTree::Group(group) => {
                    let (open, close) = match group.delimiter() {
                        Delimiter::Parenthesis => ("(", ")"),
                        Delimiter::Bracket => ("[", "]"),
                        Delimiter::Brace => ("{", "}"),
                        Delimiter::None => ("<", ">"),
                    };
                    all.push((open.to_owned(), group.span_open()));
                    flat(group.stream(), all);
                    all.push((close.to_owned(), group.span_close()));
                }
                TokenTree::Ident(name) => all.push((format!("i {name}"), name.span())),
                TokenTree::Punct(sign) => {
                    let kind = if sign.spacing() == Spacing::Joint { "j" } else { "p" };
                    all.push((format!("{kind} {}", sign.as_char()), sign.span()));
                }
                TokenTree::Literal(literal) => {
                    let text = literal.to_string().replace('\\', "\\\\");
                    let text = text.replace('\n', "\\n").replace('\r', "\\r");
                    all.push((format!("l {text}"), literal.span()));
                }
            }
        }
    }

    /// `#4 bytes(7..9)`: the number of the context, and the whole. Stable Rust has no other way to tell two spans apart.
    fn parts(span: Span) -> Option<(String, String)> {
        let text = format!("{span:?}");
        let (context, place) = text.split_once(' ')?;
        let number = context.strip_prefix('#')?;
        let is_known = number.bytes().all(|byte| byte.is_ascii_digit())
            && place.starts_with("bytes(")
            && place.ends_with(')');
        is_known.then(|| (context.to_owned(), text.clone()))
    }

    std::thread_local!(static IS_INSIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

    /// `run`: the macro itself.
    pub fn call(
        package: &str,
        kind: &str,
        name: &str,
        inputs: &[TokenStream],
        run: impl FnOnce() -> TokenStream,
    ) -> TokenStream {
        // A macro can call another entry of its package as a function. rustc does not see that.
        let path = std::env::var_os("PLOKE_RECORD_TO").filter(|_| !IS_INSIDE.replace(true));
        let Some(path) = path else {
            return run();
        };
        let mut lines = format!("CALL\t{package}\t{kind}\t{name}\n");
        let (mut given, mut by_span, mut by_context) = (Vec::new(), HashMap::new(), HashMap::new());
        for input in inputs {
            lines.push_str("IN\n");
            let first = given.len();
            flat(input.clone(), &mut given);
            for (at, (text, span)) in given.iter().enumerate().skip(first) {
                lines.push_str(text);
                lines.push('\n');
                // One without brackets is around what `$type:ty` has matched, and has its span. Nobody wrote it.
                let is_group = text == "<" || text == ">";
                if let Some((context, whole)) = parts(*span).filter(|_| !is_group) {
                    by_span.entry(whole).or_insert_with(Vec::new).push(at);
                    by_context.entry(context).or_insert(at);
                }
            }
        }
        let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run));
        IS_INSIDE.set(false);
        match &made {
            Ok(made) => {
                lines.push_str("OUT\n");
                let (call, mixed) = (parts(Span::call_site()), parts(Span::mixed_site()));
                let mut all = Vec::new();
                flat(made.clone(), &mut all);
                for (text, span) in all {
                    let from = match parts(span) {
                        None => "?".to_owned(),
                        Some((context, whole)) => match by_span.get(&whole) {
                            Some(same) => {
                                // The tokens of a comment have one span.
                                let is_same = |at: &&usize| given[**at].0 == text;
                                format!("={}", same.iter().find(is_same).unwrap_or(&same[0]))
                            }
                            None if call.as_ref().is_some_and(|it| it.0 == context) => "c".to_owned(),
                            None if mixed.as_ref().is_some_and(|it| it.0 == context) => "m".to_owned(),
                            None => match by_context.get(&context) {
                                Some(at) => format!("~{at}"),
                                None => "?".to_owned(),
                            },
                        },
                    };
                    lines.push_str(&from);
                    lines.push(' ');
                    lines.push_str(&text);
                    lines.push('\n');
                }
            }
            Err(_) => lines.push_str("PANIC\n"),
        }
        lines.push_str("END\n");
        let file = std::fs::OpenOptions::new().create(true).append(true).open(&path);
        let written = file.and_then(|mut file| file.write_all(lines.as_bytes()));
        written.expect("the record can be written");
        match made {
            Ok(made) => made,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }
}
