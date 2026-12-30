//! Names in a text that is not parsed. This tells what a macro or a package can bring without expanding or
//! parsing it. Words in comments and strings count too, so it can only say too much.

/// A name or a keyword, without `r#`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Word<'a> {
    pub(crate) text: &'a str,
    /// What stands between the last word and this one.
    gap: &'a str,
    /// What comes after it.
    after: &'a str,
}

impl Word<'_> {
    /// `name!`, but not `name != other`.
    pub(super) fn is_called(&self) -> bool {
        let after = self.after.trim_start();
        after.starts_with('!') && !after.starts_with("!=") && self.text != "macro_rules"
    }

    /// Whether an item starts here that gives a name to a module or a macro.
    pub(super) fn declares(&self) -> bool {
        match self.text {
            "macro_rules" | "mod" | "use" => true,
            "extern" => self.after.trim_start().starts_with("crate"),
            _ => false,
        }
    }
}

pub(crate) fn words(text: &str) -> impl Iterator<Item = Word<'_>> {
    let is_part = |c: char| c == '_' || c.is_alphanumeric();
    let mut rest = text;
    std::iter::from_fn(move || {
        let mut start = rest.find(is_part)?;
        if rest[start..].starts_with("r#") {
            start += 2 + rest[start + 2..].find(is_part)?;
        }
        let (gap, word) = rest.split_at(start);
        let end = word.find(|c| !is_part(c)).unwrap_or(word.len());
        let (text, after) = word.split_at(end);
        rest = after;
        Some(Word { text, gap, after })
    })
}

/// The names of modules and macros that items in this text bring: those after `macro_rules!`, `mod`,
/// `extern crate` and `as`, and the last ones in the paths of a `use`.
pub(super) fn declarations(text: &str) -> impl Iterator<Item = &str> {
    let mut before = "";
    let mut is_in_use = false;
    words(text).filter_map(move |word| {
        is_in_use &= !word.gap.contains(';');
        let after = word.after.trim_start();
        let is_last = is_in_use && (after.is_empty() || after.starts_with([';', ',', '}']));
        let is_named = matches!(before, "macro_rules" | "mod" | "crate" | "as");
        is_in_use |= word.text == "use";
        before = word.text;
        (is_last || is_named).then_some(word.text)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_declared_by_its_line() {
        let text = "macro_rules! one { () => { called! {} } }\nmod r#two { let used = core::three(); }\n\
                    extern crate four as five;\npub use core::{six, seven::{self as eight, nine}};\nuse ten::*; eleven, twelve;";
        let mut declared: Vec<_> = declarations(text).collect();
        declared.sort();
        let expected = ["eight", "five", "four", "nine", "one", "six", "two"];
        assert_eq!(declared, expected);
    }

    #[test]
    fn a_word_can_be_a_call_or_start_an_item() {
        let text =
            "a! {} b != c; d ! () macro_rules! e {} extern \"C\" {} extern crate f; mod g; r#use";
        let called: Vec<_> = words(text)
            .filter(Word::is_called)
            .map(|word| word.text)
            .collect();
        assert_eq!(called, ["a", "d"]);
        let items: Vec<_> = words(text)
            .filter(Word::declares)
            .map(|word| word.text)
            .collect();
        assert_eq!(items, ["macro_rules", "extern", "mod", "use"]);
    }
}
