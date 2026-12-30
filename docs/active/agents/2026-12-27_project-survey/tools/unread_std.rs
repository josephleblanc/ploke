//! Which files of the standard library `syn` cannot read. Throwaway, for design-bodies-independent.md: `unread_std <library folder>`.
fn main() {
    let root = std::env::args().nth(1).unwrap();
    for entry in walkdir::WalkDir::new(root).into_iter().filter_map(Result::ok) {
        let path = entry.path();
        if path.extension().is_none_or(|end| end != "rs") { continue; }
        let text = std::fs::read_to_string(path).unwrap();
        if let Err(error) = syn::parse_file(&text) {
            let line = text.lines().nth(error.span().start().line - 1).unwrap_or("").trim().to_string();
            println!("{} | {error} | {}", path.display(), line.chars().take(90).collect::<String>());
        }
    }
}
