//! Code that `syn` gives back as plain tokens is not in the graph. It is listed, so that it is not lost without a word.

use std::path::Path;

use syn_parser::parser::nodes::{GraphNode, MacroCallOwner, UnreadItem};
use syn_parser::{GraphAccess, try_run_phases_and_merge};

/// Four items of it are not read. The others are switched off or in the body of a function or macro.
const LIB: &str = r#"
pub struct Bus;
impl Bus {
    /// How many.
    #[cfg(unix)]
    #[given(later)]
    pub const LIMIT: u8;
    #[cfg(windows)]
    const OFF: u8;
    #[cfg_attr(unix, cfg(windows))]
    const ALSO_OFF: u8;
}
pub trait Named {
    fn name(&self);
    pub fn seen(&self);
}
trait Short = Named + Send;
pub macro later($name:ident) { fn $name() { trait Not = Named; } }
fn body() { trait Hidden = Named; }
#[cfg(windows)]
mod gone { trait Other = Named; }
"#;

/// Where it is, its code, how it is shown, and its conditions.
type Shown = (String, String, String, Vec<String>);

fn in_place<'a>(found: &'a [Shown], place: &str) -> Vec<(&'a str, &'a str, Vec<String>)> {
    let items = found.iter().filter(|item| item.0 == place);
    let items = items.map(|(_, code, text, cfgs)| (&code[..], &text[..], cfgs.clone()));
    items.collect()
}

fn unread(edition: &str, text: &str) -> Vec<Shown> {
    let folder = tempfile::tempdir().expect("a folder");
    let manifest =
        format!("[package]\nname = \"unread\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
    std::fs::create_dir(folder.path().join("src")).expect("a folder");
    std::fs::write(folder.path().join("Cargo.toml"), manifest).expect("a manifest");
    std::fs::write(folder.path().join("src/lib.rs"), text).expect("a file");
    let mut output = try_run_phases_and_merge(folder.path()).expect("the package parses");
    let graph = output.extract_merged_graph().expect("a graph");
    let owner = |owner| match owner {
        MacroCallOwner::Module(id) => {
            let module = graph.modules().iter().find(|node| node.id == id);
            format!("mod {}", module.expect("a module").name())
        }
        MacroCallOwner::Impl(_) => "impl".to_string(),
        MacroCallOwner::Trait(_) => "trait".to_string(),
        MacroCallOwner::Initializer(_) => "value".to_string(),
    };
    let show = |item: &UnreadItem| {
        assert_eq!(item.file, Path::new("src/lib.rs"));
        let code = text[item.span.0..item.span.1].to_string();
        let cfgs = item.cfgs.clone();
        (owner(item.owner), code, item.text.clone(), cfgs)
    };
    let mut found: Vec<_> = graph.unread_items().iter().map(show).collect();
    found.sort();
    found
}

/// In edition 2015 this is an error of `syn` 1.
#[test]
fn an_import_with_two_absolute_paths_is_listed() {
    let import = "pub use {::std::fmt, ::std::io};";
    let text = format!("mod inner {{ {import} #[cfg(windows)] {import} }}");
    let found = unread("2021", &text);
    let shown = "pub use { :: std :: fmt , :: std :: io } ;";
    assert_eq!(in_place(&found, "mod inner"), [(import, shown, vec![])]);
    assert_eq!(found.len(), 1);
}

#[test]
fn what_the_parser_cannot_name_is_listed() {
    for edition in ["2015", "2021"] {
        let found = unread(edition, LIB);
        let of = |place| in_place(&found, place);
        let consts = of("impl");
        let code = "/// How many.\n    #[cfg(unix)]\n    #[given(later)]\n    pub const LIMIT: u8;";
        let shown = "# [cfg (unix)] # [given (later)] pub const LIMIT : u8 ;";
        let expected = [(code, shown, vec!["unix".to_string()])];
        assert_eq!(consts, expected, "edition {edition}");

        let root: Vec<_> = of("mod crate").into_iter().map(|(code, ..)| code).collect();
        let macro_code = "pub macro later($name:ident) { fn $name() { trait Not = Named; } }";
        assert_eq!(
            root,
            [macro_code, "trait Short = Named + Send;"],
            "edition {edition}"
        );
        assert_eq!(found.len(), 4, "edition {edition}: {found:#?}");
        let items: Vec<_> = of("trait").into_iter().map(|(code, ..)| code).collect();
        assert_eq!(items, ["pub fn seen(&self);"], "edition {edition}");
    }
}
