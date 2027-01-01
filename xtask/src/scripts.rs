//! What ploke does not know since a build script has left no result. That is found in the build folder of Cargo, so two runs for
//! the same commit give other answers if something else was built before one of them. Whoever compares two has to see that.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use itertools::Itertools as _;
use syn_parser::ParsedWorkspace;
use syn_parser::parser::ScriptProblem;

/// What stands in front of them in a file of `check-reach --pieces`.
const START: &str = "# build scripts without a result:";

/// The packages with a build script of which nobody knows what it says now: `NotSaved` and others, each with its packages.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Scripts(BTreeMap<String, String>);

impl Scripts {
    /// Of the members, and of the packages that they use.
    pub fn of(parsed: &ParsedWorkspace, others: Vec<ScriptProblem>) -> Self {
        let members = parsed.crates.iter().map(|of| &of.crate_context);
        let members = members.filter_map(ScriptProblem::of);
        let all = members.chain(others);
        Self(all.map(|one| (one.package, one.kind.to_string())).collect())
    }

    /// For the top of a report on the code in `dir`. Empty if there are none.
    pub fn text(&self, dir: &Path) -> String {
        if self.0.is_empty() {
            return String::new();
        }
        let mut text = format!(
            "The build scripts of {} packages have left no result that holds now. What they decide counts as unknown, and so does\n\
             all that depends on it. Before this run: `cargo check --workspace --tests` in {}\n",
            self.0.len(),
            dir.display()
        );
        let kinds = self.0.iter().map(|(package, kind)| (kind, package));
        for (kind, packages) in kinds.into_group_map().into_iter().sorted() {
            let _ = writeln!(text, "  {kind}: {}", packages.iter().format(", "));
        }
        text
    }

    /// The first line of a file with answers.
    pub fn line(&self) -> String {
        let all = self.0.iter();
        let all = all.map(|(package, kind)| format!("\t{package}: {kind}"));
        format!("{START}{}\n", all.format(""))
    }

    /// Takes that line from a file. `None` if an older program wrote it.
    pub fn split(text: &str) -> (Option<Self>, &str) {
        let Some((line, rest)) = text.split_once('\n') else {
            return (None, text);
        };
        let Some(all) = line.strip_prefix(START) else {
            return (None, text);
        };
        let all = all.split('\t').filter_map(|one| one.rsplit_once(": "));
        let all = all.map(|(package, kind)| (package.to_string(), kind.to_string()));
        (Some(Self(all.collect())), rest)
    }

    /// Which packages one of two runs knew more about. `None` if both knew the same.
    pub fn difference(&self, earlier: &Self) -> Option<String> {
        let (now, before) = (&self.0, &earlier.0);
        let names = before.keys().chain(now.keys()).sorted().dedup();
        let says = |of: &BTreeMap<String, String>, name: &String| {
            of.get(name).map_or("known", |kind| kind).to_string()
        };
        let changed = names.filter(|name| before.get(*name) != now.get(*name));
        let changed = changed
            .map(|name| {
                format!(
                    "  {name}: {} earlier, {} now\n",
                    says(before, name),
                    says(now, name)
                )
            })
            .join("");
        (!changed.is_empty()).then_some(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scripts(all: &[(&str, &str)]) -> Scripts {
        let all = all.iter();
        Scripts(all.map(|(a, b)| (a.to_string(), b.to_string())).collect())
    }

    #[test]
    fn the_first_line_of_a_file_says_what_was_known() {
        let some = scripts(&[("libc 0.2.1", "NotSaved"), ("own 1.0.0", "InputChanged")]);
        for one in [scripts(&[]), some] {
            let text = one.line() + "clear\tp::a\n";
            assert_eq!(Scripts::split(&text), (Some(one), "clear\tp::a\n"));
        }
        let older = "clear\tp::a\n";
        assert_eq!(Scripts::split(older), (None, older));
    }

    #[test]
    fn the_report_names_the_packages_and_the_command() {
        let some = scripts(&[
            ("b 2.0.0", "NotSaved"),
            ("a 1.0.0", "NotSaved"),
            ("c 1.0.0", "Records"),
        ]);
        let text = some.text(Path::new("here"));
        assert!(text.contains("of 3 packages"), "{text}");
        assert!(
            text.contains("`cargo check --workspace --tests` in here"),
            "{text}"
        );
        assert!(
            text.ends_with("  NotSaved: a 1.0.0, b 2.0.0\n  Records: c 1.0.0\n"),
            "{text}"
        );
        assert_eq!(scripts(&[]).text(Path::new("here")), "");
    }
}
