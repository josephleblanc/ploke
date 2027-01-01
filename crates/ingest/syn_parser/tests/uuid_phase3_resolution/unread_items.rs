//! Code that `syn` gives back as plain tokens is not in the graph. It is listed, so that it is not lost without a word.

use std::collections::HashSet;
use std::path::Path;

use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::nodes::{
    CallOutcome, GraphNode, ItemSpan, MacroCallOwner, UnreadCause, UnreadItem,
};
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

fn parsed(edition: &str, text: &str) -> ParsedCodeGraph {
    let folder = tempfile::tempdir().expect("a folder");
    let manifest =
        format!("[package]\nname = \"unread\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
    std::fs::create_dir(folder.path().join("src")).expect("a folder");
    std::fs::write(folder.path().join("Cargo.toml"), manifest).expect("a manifest");
    std::fs::write(folder.path().join("src/lib.rs"), text).expect("a file");
    let mut output = try_run_phases_and_merge(folder.path()).expect("the package parses");
    output.extract_merged_graph().expect("a graph")
}

fn unread(edition: &str, text: &str) -> Vec<Shown> {
    let graph = parsed(edition, text);
    let owner = |owner| match owner {
        MacroCallOwner::Module(id) => {
            let module = graph.modules().iter().find(|node| node.id == id);
            format!("mod {}", module.expect("a module").name())
        }
        MacroCallOwner::Impl(_) => "impl".to_string(),
        MacroCallOwner::Trait(_) => "trait".to_string(),
        MacroCallOwner::Initializer(_) => "value".to_string(),
        MacroCallOwner::Code(_) => "code".to_string(),
    };
    let show = |item: &UnreadItem| {
        assert_eq!(item.file, Path::new("src/lib.rs"));
        let code = text[item.span.written().expect("in the file")].to_string();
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

/// The call is expanded, and what it made that is no item of the graph is listed with the call and its place in the text.
#[test]
fn what_a_macro_makes_and_the_parser_cannot_name_is_listed() {
    let text = r#"
macro_rules! make { ($name:ident) => {
    struct $name;
    impl $name { #[cfg(unix)] const LIMIT: u8; #[cfg(windows)] const OFF: u8; }
    trait Short = Send;
    unsafe extern "C" { safe fn beep(); }
} }
macro_rules! as_is { ($($item:item)*) => { $($item)* }; }
#[cfg(unix)]
make!(Lamp);
as_is! { trait Given = Send; }
"#;
    for edition in ["2015", "2021"] {
        let graph = parsed(edition, text);
        let calls = graph.macro_calls();
        assert_eq!(calls.len(), 2, "edition {edition}");
        let mut found = Vec::new();
        for item in graph.unread_items() {
            let of = item.span.call().expect("it came through a call");
            let call = calls.iter().find(|call| call.id == of).expect("the call");
            assert_eq!(call.outcome, CallOutcome::Expanded, "edition {edition}");
            let code = match item.span {
                ItemSpan::Made { start, end, .. } => {
                    let made = call.made_text.as_ref().expect("the made text");
                    made[start as usize..end as usize].to_string()
                }
                ItemSpan::Written { .. } => text[item.span.written().unwrap()].to_string(),
            };
            let code: String = code.split_whitespace().collect();
            let in_impl = matches!(item.owner, MacroCallOwner::Impl(_));
            found.push((code, call.path.join("::"), in_impl, item.cfgs.clone()));
        }
        found.sort();
        let unix = || "unix".to_string();
        let expected = [
            (
                "#[cfg(unix)]constLIMIT:u8;",
                "make",
                true,
                vec![unix(), unix()],
            ),
            ("traitGiven=Send;", "as_is", false, vec![]),
            ("traitShort=Send;", "make", false, vec![unix()]),
        ];
        let expected = expected
            .map(|(code, path, in_impl, cfgs)| (code.to_string(), path.to_string(), in_impl, cfgs));
        assert_eq!(found, expected, "edition {edition}");
        // The rest of what the call made is there.
        assert_eq!(graph.impls().len(), 1);
        let beep = &graph.functions()[0];
        assert_eq!((beep.name(), beep.header.is_unsafe), ("beep", false));
    }
}

/// Only `syn` 2 gives such a method as plain tokens.
#[test]
fn a_method_without_a_body_is_a_method() {
    let text = "pub struct Bus;
impl Bus {
    /// Later.
    #[inline]
    pub unsafe fn send(&self, byte: u8) -> u8;
    fn stop() {}
}
";
    for edition in ["2015", "2021"] {
        let graph = parsed(edition, text);
        assert_eq!(graph.unread_items().len(), 0, "edition {edition}");
        let methods = &graph.impls()[0].methods;
        let bodies = methods
            .iter()
            .map(|node| (node.name(), node.body.as_deref()));
        let expected = [("send", None), ("stop", Some("{ }"))];
        assert_eq!(bodies.collect::<Vec<_>>(), expected, "edition {edition}");
        let send = &methods[0];
        assert_eq!(send.docstring.as_deref().map(str::trim), Some("Later."));
        assert_eq!(send.attributes[0].name, "inline");
        assert_eq!((send.parameters.len(), send.header.is_unsafe), (2, true));
        assert!(send.return_type.is_some());
        let code = &text[send.span.written().expect("in the file")];
        assert!(
            code.starts_with("///") && code.ends_with("-> u8;"),
            "{code}"
        );
    }
}

/// rustc stops with E0583. Here the rest of the package is in the graph, and each such line is listed once, also if two
/// targets have it.
#[test]
fn a_module_without_a_file_is_listed() {
    let shared = "pub struct Kept;\npub mod deep { #[cfg(unix)] pub mod lost; }\n";
    for edition in ["2015", "2021"] {
        let folder = tempfile::tempdir().expect("a folder");
        let manifest =
            format!("[package]\nname = \"unread\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
        std::fs::create_dir(folder.path().join("src")).expect("a folder");
        for (file, text) in [
            ("Cargo.toml", &manifest[..]),
            ("src/lib.rs", "mod shared;\n#[cfg(windows)] mod off;\n"),
            ("src/main.rs", "mod shared;\nfn main() {}\n"),
            ("src/shared.rs", shared),
            // No target has it, so what it lacks does not count.
            ("src/unused.rs", "mod other;\n"),
        ] {
            std::fs::write(folder.path().join(file), text).expect("a file");
        }
        let mut output = try_run_phases_and_merge(folder.path()).expect("the package parses");
        let graph = output.extract_merged_graph().expect("a graph");
        // The library and the program each have the file.
        assert_eq!(graph.defined_types().len(), 2);
        let deep = graph.modules().iter().filter(|node| node.name() == "deep");
        let deep: HashSet<_> = deep.map(|node| MacroCallOwner::Module(node.id)).collect();
        let owners: HashSet<_> = graph.unread_items().iter().map(|item| item.owner).collect();
        assert_eq!((owners.len(), owners), (2, deep), "edition {edition}");
        let [item, _] = graph.unread_items() else {
            panic!("edition {edition}: {:#?}", graph.unread_items());
        };
        assert_eq!(item.cause.kind_str(), "NoFile");
        assert_eq!(
            (&item.text[..], &item.cfgs[..]),
            ("mod lost ;", &["unix".to_string()][..])
        );
        assert_eq!(item.file, Path::new("src/shared.rs"));
        let code = &shared[item.span.written().expect("in the file")];
        assert_eq!(code, "#[cfg(unix)] pub mod lost;");
    }
}
