//! `format_args!`: which `fmt` runs for which argument, as in `rustc_parse_format` and `rustc_ast_lowering/src/format.rs`.

use super::*;
use syn::ext::IdentExt as _;
use syn::parse::Parser as _;

/// Which argument is meant.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Asked {
    Number(usize),
    Name(String),
}

/// `{..}` in the text.
#[derive(Debug, PartialEq, Eq)]
struct Hole {
    value: Asked,
    /// The function that rustc calls for it.
    how: &'static str,
    /// The arguments for the width and the precision.
    counts: Vec<Asked>,
}

fn asked(word: &str) -> Option<Asked> {
    match word.parse() {
        Ok(number) => Some(Asked::Number(number)),
        Err(_) => syn::Ident::parse_any
            .parse_str(word.trim_start_matches("r#"))
            .ok()
            .map(|_| Asked::Name(word.to_string())),
    }
}

/// The holes of a text, or what is wrong with it.
fn holes(text: &str) -> Result<Vec<Hole>, String> {
    let mut holes = Vec::new();
    // `{}` takes the next argument, and `.*` the one before that
    let mut next = 0;
    let mut take_next = || {
        next += 1;
        Asked::Number(next - 1)
    };
    let mut rest = text;
    while let Some(at) = rest.find(['{', '}']) {
        let is_open = rest[at..].starts_with('{');
        let after = &rest[at + 1..];
        if after.starts_with(if is_open { '{' } else { '}' }) {
            rest = &after[1..];
            continue;
        }
        if !is_open {
            return Err("a `}` without `{`".to_string());
        }
        // The fill can be any letter, also `}`
        let colon = after.find([':', '}']).ok_or("a `{` without `}`")?;
        let (name, spec, end) = match after[colon..].starts_with(':') {
            false => (&after[..colon], "", colon),
            true => {
                let spec = &after[colon + 1..];
                let mut letters = spec.char_indices();
                let fill = letters.next();
                let has_fill = matches!(letters.next(), Some((_, '<' | '^' | '>')));
                let start = match fill {
                    Some((_, letter)) if has_fill => letter.len_utf8(),
                    _ => 0,
                };
                let end = spec[start..].find('}').ok_or("a `{` without `}`")? + start;
                (&after[..colon], &spec[start..end], colon + 1 + end)
            }
        };
        rest = &after[end + 1..];

        let name = name.trim();
        let mut counts = Vec::new();
        let mut spec = spec.trim_end();
        spec = spec.trim_start_matches(['<', '^', '>']);
        spec = spec.trim_start_matches(['+', '-']);
        spec = spec.trim_start_matches('#');
        if spec.starts_with('0') && !spec.starts_with("0$") {
            spec = &spec[1..];
        }
        let mut count = |spec: &mut &str| -> Result<(), String> {
            let is_word = |letter: char| !(letter.is_alphanumeric() || letter == '_');
            let end = spec.find(is_word).unwrap_or(spec.len());
            if spec[end..].starts_with('$') {
                let word = &spec[..end];
                counts.push(asked(word).ok_or(format!("`{word}$` is no argument"))?);
                *spec = &spec[end + 1..];
            } else {
                *spec = spec.trim_start_matches(|letter: char| letter.is_ascii_digit());
            }
            Ok(())
        };
        count(&mut spec)?;
        if let Some(precision) = spec.strip_prefix('.') {
            spec = precision;
            match spec.strip_prefix('*') {
                Some(after) => {
                    spec = after;
                    counts.push(take_next());
                }
                None => count(&mut spec)?,
            }
        }
        let how = match spec {
            "" => "new_display",
            "?" | "x?" | "X?" | "#?" => "new_debug",
            "x" => "new_lower_hex",
            "X" => "new_upper_hex",
            "o" => "new_octal",
            "b" => "new_binary",
            "p" => "new_pointer",
            "e" => "new_lower_exp",
            "E" => "new_upper_exp",
            other => return Err(format!("`{other}` is no way to write a value")),
        };
        let value = match name {
            "" => take_next(),
            name => asked(name).ok_or(format!("`{name}` is no argument"))?,
        };
        holes.push(Hole { value, how, counts });
    }
    Ok(holes)
}

/// An argument of the call.
enum Value {
    Written(std::ops::Range<usize>),
    /// `{x}` means the `x` where the text was written.
    Captured(String),
}

pub(super) fn arguments(
    argument: &Tokens,
    eager: &mut Eager<'_>,
    fresh: &mut dyn FnMut(Context) -> Context,
) -> Result<Tokens, ExpandError> {
    let unparsable = |message: String| ExpandError::Unparsable {
        kind: Fragment::Literal,
        found: argument.text().to_string(),
        message,
    };
    let mut parts = Expressions::of(argument);
    let first = parts.next().ok_or(ExpandError::NoRule {
        found: "the end".to_string(),
    })??;
    let text = text_at(&argument.slice(first.clone()), eager)?;
    let text = text.ok_or_else(|| unparsable("only the build knows the text".to_string()))?;

    let mut values: Vec<(Option<String>, Value)> = Vec::new();
    while parts.at < argument.len() {
        let mut name = None;
        let start = parts.at;
        if argument.is_name(start) && start + 1 < argument.len() && argument.whole(start + 1) == "="
        {
            name = Some(argument.text_of(start).trim_start_matches("r#").to_string());
            parts.at += 2;
        }
        let Some(value) = parts.next() else {
            return Err(unparsable("a name without a value".to_string()));
        };
        values.push((name, Value::Written(value?)));
    }
    let written = values.len();

    let holes = holes(&text).map_err(unparsable)?;
    let mut number = |asked: Asked| -> Result<usize, ExpandError> {
        match asked {
            Asked::Number(number) if number < written => Ok(number),
            Asked::Number(number) => Err(unparsable(format!("there is no argument {number}"))),
            Asked::Name(name) => {
                let name = name.trim_start_matches("r#");
                let known = values
                    .iter()
                    .position(|(own, _)| own.as_deref() == Some(name));
                Ok(known.unwrap_or_else(|| {
                    values.push((Some(name.to_string()), Value::Captured(name.to_string())));
                    values.len() - 1
                }))
            }
        }
    };
    // One for each argument and way to write it
    let mut runs: Vec<(usize, &str)> = Vec::new();
    for hole in holes {
        let value = number(hole.value)?;
        let mut all = vec![(value, hole.how)];
        for count in hole.counts {
            all.push((number(count)?, "from_usize"));
        }
        for run in all {
            if !runs.contains(&run) {
                runs.push(run);
            }
        }
    }

    // In the order of the arguments, each once: then nothing has to be kept in between
    let is_plain =
        runs.len() == values.len() && runs.iter().enumerate().all(|(at, run)| at == run.0);
    let literal = argument.slice(first);
    let context = literal.get(0).map_or(Context::ROOT, |token| token.context);
    let own = fresh(context);

    // `Arguments::new` takes bytes (`expand_format_args` in `rustc_ast_lowering/src/format.rs`). There they are a code for the
    // whole text, and here the text itself, which nobody reads.
    let text = match values.is_empty() {
        true => format!("{text:?}"),
        false => format!("b\"{}\"", text.as_bytes().escape_ascii()),
    };
    let mut made = Writer::default();
    made.word(TokenKind::Literal, &text);
    let sign = TokenKind::Punct { joint: false };
    made.word(sign, ";");
    let write_value = |made: &mut Writer, value: &Value| match value {
        Value::Written(range) => copy_expression(made, argument, range.clone()),
        Value::Captured(name) => {
            let is_plain = name == "self" || syn::parse_str::<syn::Ident>(name).is_ok();
            let name = if is_plain {
                name.clone()
            } else {
                format!("r#{name}")
            };
            made.word_from(TokenKind::Ident, &name, None, context);
        }
    };
    let names = |at: usize| format!("arg{at}");
    if is_plain {
        made.word(sign, ";");
        for (at, how) in &runs {
            made.word(TokenKind::Ident, how);
            write_value(&mut made, &values[*at].1);
            made.word(sign, ",");
        }
    } else {
        for (at, (_, value)) in values.iter().enumerate() {
            made.word_from(TokenKind::Ident, &names(at), None, own);
            write_value(&mut made, value);
            made.word(sign, ",");
        }
        made.word(sign, ";");
        for (at, how) in &runs {
            made.word(TokenKind::Ident, how);
            made.word_from(TokenKind::Ident, &names(*at), None, own);
            made.word(sign, ",");
        }
    }
    let rules = &table().by_name["arguments"].rules;
    rules.expand_in(&made.finish(), StandardCrate::Core.index(), fresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(text: &str) -> Vec<(String, &'static str, usize)> {
        let holes = holes(text).expect("the text is right").into_iter();
        let shown = holes.map(|hole| {
            let value = match hole.value {
                Asked::Number(number) => number.to_string(),
                Asked::Name(name) => name,
            };
            (value, hole.how, hole.counts.len())
        });
        shown.collect()
    }

    #[test]
    fn a_hole_says_which_function_runs() {
        let one = |value: &str, how, counts| (value.to_string(), how, counts);
        assert_eq!(runs("{{}} no hole"), []);
        assert_eq!(
            runs("{} {:?}"),
            [one("0", "new_display", 0), one("1", "new_debug", 0)]
        );
        assert_eq!(
            runs("{x:#?}{0:>8}"),
            [one("x", "new_debug", 0), one("0", "new_display", 0)]
        );
        assert_eq!(
            runs("{:}<5}{:08.3e}"),
            [one("0", "new_display", 0), one("1", "new_lower_exp", 0)]
        );
        assert_eq!(runs("{:.*}"), [one("1", "new_display", 1)]);
        assert_eq!(runs("{:>width$.prec$x}"), [one("0", "new_lower_hex", 2)]);
        assert_eq!(
            runs("{:#010x} {:02X?}"),
            [one("0", "new_lower_hex", 0), one("1", "new_debug", 0)]
        );
    }

    #[test]
    fn a_wrong_text_is_an_error() {
        for text in ["{", "}", "{:y}", "{a b}", "{:q$}{:-}}"] {
            let is_error = holes(text).is_err();
            assert_eq!(is_error, true, "{text}");
        }
    }
}
