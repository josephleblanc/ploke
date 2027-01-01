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
    /// Nothing is said about the width and the like.
    is_plain: bool,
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
        let is_plain = spec.is_empty();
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
        holes.push(Hole {
            value,
            how,
            is_plain,
            counts,
        });
    }
    Ok(holes)
}

/// An argument of the call.
enum Value {
    Written(Tokens),
    /// `{x}` means the `x` where the text was written.
    Captured(String, Context),
}

impl Value {
    /// Without the brackets and `&` around it, for which rustc does not care here.
    fn inside(&self) -> Option<Tokens> {
        let Self::Written(tokens) = self else {
            return None;
        };
        let mut tokens = without_fragments(tokens);
        loop {
            let end = tokens.len();
            let range = match tokens.kind(0)? {
                TokenKind::Open(Bracket::Paren) if tokens.after_tree(0) == end => 1..end - 1,
                TokenKind::Punct { .. } if matches!(tokens.whole(0), "&" | "&&") => {
                    let start = tokens.width(0);
                    let is_mut = start < end && tokens.text_of(start) == "mut";
                    start + usize::from(is_mut)..end
                }
                _ => return Some(tokens),
            };
            tokens = without_fragments(&tokens.slice(range));
        }
    }

    /// The argument, if this is a call of `format_args!`.
    fn format(&self, inner: &mut dyn InnerCalls) -> Option<Tokens> {
        let tokens = self.inside()?;
        let sign = (0..tokens.len()).find(|at| tokens.whole(*at) == "!")?;
        let is_call = matches!(tokens.kind(sign + 1), Some(TokenKind::Open(_)))
            && tokens.after_tree(sign + 1) == tokens.len();
        (is_call && inner.is_format(&tokens)).then(|| tokens.slice(sign + 2..tokens.len() - 1))
    }

    /// Whether rustc writes it into the text: `try_inline_lit`. A number has to fit into its type.
    fn is_text(&self) -> bool {
        let Some(tokens) = self.inside().filter(|tokens| tokens.len() == 1) else {
            return false;
        };
        match syn::parse_str(tokens.text()) {
            Ok(syn::Lit::Str(_)) => true,
            Ok(syn::Lit::Int(number)) => number.base10_parse::<u128>().is_ok_and(|value| {
                value
                    <= match number.suffix() {
                        "" | "i32" => i32::MAX as u128,
                        "i8" => i8::MAX as u128,
                        "i16" => i16::MAX as u128,
                        "i64" | "isize" => i64::MAX as u128,
                        "i128" => i128::MAX as u128,
                        "u8" => u8::MAX as u128,
                        "u16" => u16::MAX as u128,
                        "u32" => u32::MAX as u128,
                        "u64" | "usize" => u64::MAX as u128,
                        _ => u128::MAX,
                    }
            }),
            _ => false,
        }
    }
}

/// A hole with the numbers of its arguments.
struct Use {
    value: usize,
    how: &'static str,
    is_plain: bool,
    counts: Vec<usize>,
}

impl Use {
    fn numbers(&mut self) -> impl Iterator<Item = &mut usize> {
        std::iter::once(&mut self.value).chain(&mut self.counts)
    }
}

/// What one call of `format_args!` says.
struct Format {
    text: String,
    values: Vec<Value>,
    uses: Vec<Use>,
}

impl Format {
    /// `flatten_format_args`: what `format_args!` in an argument says becomes a part of this one.
    fn flatten(&mut self, inner: &mut dyn InnerCalls) {
        let mut at = 0;
        while let Some(own) = self.uses.get(at) {
            let value = own.value;
            let is_only = self.uses.iter().filter(|one| one.value == value).count() == 1;
            let can_be = is_only && matches!(own.how, "new_display" | "new_debug");
            let argument = can_be.then(|| self.values[value].format(inner)).flatten();
            // One that is wrong, or whose text only the build knows, stays a call.
            let Some(found) = argument.and_then(|own| Format::read(&own, inner).ok()) else {
                at += 1;
                continue;
            };
            let more = found.values.len();
            for number in self.uses.iter_mut().flat_map(Use::numbers) {
                if *number > value {
                    *number = *number + more - 1;
                }
            }
            let uses = found.uses.into_iter().map(|mut one| {
                one.numbers().for_each(|number| *number += value);
                one
            });
            self.uses.splice(at..=at, uses);
            self.values.splice(value..=value, found.values);
        }
    }

    /// `inline_literals`: `{}` of a literal is a part of the text.
    fn inline(&mut self) {
        let is_text: Vec<_> = self.values.iter().map(Value::is_text).collect();
        self.uses
            .retain(|one| !(one.how == "new_display" && one.is_plain && is_text[one.value]));
        let mut is_used = vec![false; self.values.len()];
        for number in self.uses.iter_mut().flat_map(Use::numbers) {
            is_used[*number] = true;
        }
        let stays = |at: usize| is_used[at] || !is_text[at];
        for number in self.uses.iter_mut().flat_map(Use::numbers) {
            *number = (0..*number).filter(|at| stays(*at)).count();
        }
        let mut at = 0..;
        self.values.retain(|_| stays(at.next().expect("no end")));
    }

    fn read(argument: &Tokens, inner: &mut dyn InnerCalls) -> Result<Self, ExpandError> {
        let unparsable = |message: String| ExpandError::Unparsable {
            kind: Fragment::Literal,
            found: argument.text().to_string(),
            message,
        };
        let mut parts = Expressions::of(argument);
        let first = parts.next().ok_or(ExpandError::NoRule {
            found: "the end".to_string(),
        })??;
        let literal = argument.slice(first);
        let text = text_at(&literal, inner)?;
        let text = text.ok_or_else(|| unparsable("only the build knows the text".to_string()))?;
        let context = literal.get(0).map_or(Context::ROOT, |token| token.context);

        let mut values: Vec<(Option<String>, Value)> = Vec::new();
        while parts.at < argument.len() {
            let mut name = None;
            let start = parts.at;
            if argument.is_name(start)
                && start + 1 < argument.len()
                && argument.whole(start + 1) == "="
            {
                name = Some(argument.text_of(start).trim_start_matches("r#").to_string());
                parts.at += 2;
            }
            let Some(value) = parts.next() else {
                return Err(unparsable("a name without a value".to_string()));
            };
            values.push((name, Value::Written(argument.slice(value?))));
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
                        let value = Value::Captured(name.to_string(), context);
                        values.push((Some(name.to_string()), value));
                        values.len() - 1
                    }))
                }
            }
        };
        let uses = holes.into_iter().map(|hole| {
            Ok(Use {
                value: number(hole.value)?,
                how: hole.how,
                is_plain: hole.is_plain,
                counts: hole
                    .counts
                    .into_iter()
                    .map(&mut number)
                    .collect::<Result<_, _>>()?,
            })
        });
        let uses = uses.collect::<Result<_, ExpandError>>()?;
        Ok(Self {
            text,
            values: values.into_iter().map(|(_, value)| value).collect(),
            uses,
        })
    }
}

pub(super) fn arguments(
    argument: &Tokens,
    inner: &mut dyn InnerCalls,
    fresh: &mut dyn FnMut(Context) -> Context,
) -> Result<Tokens, ExpandError> {
    let mut format = Format::read(argument, inner)?;
    // `lower_format_args`: the other one is for a text that had no arguments from the start.
    let from = match format.values.is_empty() {
        true => "from_str",
        false => "from_str_nonconst",
    };
    format.flatten(inner);
    format.inline();
    let Format { text, values, uses } = format;

    // One for each argument and way to write it
    let mut runs: Vec<(usize, &str)> = Vec::new();
    for one in uses {
        let counts = one.counts.iter().map(|count| (*count, "from_usize"));
        for run in std::iter::once((one.value, one.how)).chain(counts) {
            if !runs.contains(&run) {
                runs.push(run);
            }
        }
    }

    // In the order of the arguments, each once: then nothing has to be kept in between
    let is_plain =
        runs.len() == values.len() && runs.iter().enumerate().all(|(at, run)| at == run.0);
    let own = fresh(argument.get(0).map_or(Context::ROOT, |token| token.context));

    // `Arguments::new` takes bytes (`expand_format_args` in `rustc_ast_lowering/src/format.rs`). There they are a code for the
    // whole text, and here the text of this call as it is written, which nobody reads.
    let text = match values.is_empty() {
        true => format!("{text:?}"),
        false => format!("b\"{}\"", text.as_bytes().escape_ascii()),
    };
    let mut made = Writer::default();
    made.word(TokenKind::Literal, &text);
    let sign = TokenKind::Punct { joint: false };
    made.word(sign, ";");
    let write_value = |made: &mut Writer, value: &Value| match value {
        Value::Written(tokens) => copy_expression(made, tokens, 0..tokens.len()),
        Value::Captured(name, context) => {
            let is_plain = name == "self" || syn::parse_str::<syn::Ident>(name).is_ok();
            let name = if is_plain {
                name.clone()
            } else {
                format!("r#{name}")
            };
            made.word_from(TokenKind::Ident, &name, None, *context);
        }
    };
    let names = |at: usize| format!("arg{at}");
    if values.is_empty() {
        made.word(TokenKind::Ident, from);
        made.word(sign, ";");
    } else if is_plain {
        made.word(sign, ";");
        for (at, how) in &runs {
            made.word(TokenKind::Ident, how);
            write_value(&mut made, &values[*at]);
            made.word(sign, ",");
        }
    } else {
        for (at, value) in values.iter().enumerate() {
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
