    /// `r"a"` and `"a"` are one: rustc writes the text of a doc comment in either form.
    fn literal(s: &str) -> String {
        let text = match s.strip_prefix('r').map(|r| r.trim_matches('#')).filter(|r| r.starts_with('"')) { Some(raw) => raw.into(), None => s.replace("\\\\", "\\").replace("\\\"", "\"").replace("\\'", "'").replace("\\n", "\n").replace("\\t", "\t") };
        text.replace('\n', "\\n").replace('\t', "\\t")
    }
