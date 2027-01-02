//! `cargo xtask record-macros` on a small workspace, and what ploke then reads in the place of each derive.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use ploke_core::Answer;
use syn_parser::parser::nodes::{AnyNodeId, CallGap, CallOutcome, CallPlace, DerivedBy, GraphNode};
use syn_parser::resolve::type_resolution_v2::bodies::{LeadTo, resolve_types_and_bodies};
use syn_parser::{GraphAccess, ParserOutput, try_run_phases_and_merge};
use tempfile::TempDir;

const MACROS: &str = r##"
use proc_macro::{Delimiter, Group, Span, TokenStream, TokenTree};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The word after `struct`.
fn name(item: &TokenStream) -> TokenTree {
    let mut words = item.clone().into_iter().skip_while(|it| it.to_string() != "struct");
    words.nth(1).expect("a name")
}

/// Code with a call, and something with a derive in it.
#[proc_macro_derive(Named, attributes(named))]
pub fn named(item: TokenStream) -> TokenStream {
    format!(
        "const _: () = {{
            #[derive(Clone)] struct Inner(u8);
            impl crate::Name for {} {{ fn name(&self) -> String {{ let it = Inner(1).clone(); crate::helper(it.0); format!(\"{{}}\", crate::other()) }} }}
        }};",
        name(&item)
    ).parse().unwrap()
}

/// It does not look at its item.
#[proc_macro_derive(Beside, attributes(help))]
pub fn beside(_: TokenStream) -> TokenStream {
    "const _: () = {
        struct Only;
        impl crate::Name for Only { fn name(&self) -> String { crate::other(); String::new() } }
    };".parse().unwrap()
}

/// It calls with the span of the last word of the item, as `quote_spanned!` does with that of a type.
#[proc_macro_derive(Spanned)]
pub fn spanned(item: TokenStream) -> TokenStream {
    fn respan(stream: TokenStream, to: Span) -> TokenStream {
        let each = stream.into_iter().map(|mut tree| {
            if let TokenTree::Group(group) = &tree {
                tree = Group::new(group.delimiter(), respan(group.stream(), to)).into();
            }
            tree.set_span(to);
            tree
        });
        each.collect()
    }
    fn last(stream: TokenStream) -> Option<Span> {
        stream.into_iter().last().map(|tree| match tree {
            TokenTree::Group(group) if group.delimiter() != Delimiter::None => last(group.stream()).unwrap_or(group.span()),
            tree => tree.span(),
        })
    }
    respan(beside(item.clone()), last(item).expect("a word"))
}

/// It calls macros of another package, in the block that it makes, as the derives of serde do.
#[proc_macro_derive(Calling)]
pub fn calling(item: TokenStream) -> TokenStream {
    format!(
        "const _: () = {{
            extern crate tools as _tools;
            _tools::nothing!();
            early!();
            use _tools::cloned as early;
            _tools::defines!();
            impl crate::Name for {} {{ fn name(&self) -> String {{ _tools::run!(crate::helper(2)); Made(1).clone(); String::new() }} }}
        }};",
        name(&item)
    ).parse().unwrap()
}

/// It makes a macro, which others below could call.
#[proc_macro_derive(Rules)]
pub fn rules(_: TokenStream) -> TokenStream {
    "macro_rules! late { () => {} }".parse().unwrap()
}

static COUNT: AtomicUsize = AtomicUsize::new(0);

/// Something else each time.
#[proc_macro_derive(Counted)]
pub fn counted(item: TokenStream) -> TokenStream {
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    format!("impl {} {{ const COUNT: usize = {count}; }}", name(&item)).parse().unwrap()
}

#[proc_macro_attribute]
pub fn same(_: TokenStream, item: TokenStream) -> TokenStream {
    item
}
"##;

const TOOLS: &str = r##"
#[macro_export] macro_rules! nothing { () => {}; }
#[macro_export] macro_rules! cloned { () => { #[derive(Clone)] struct Made(u8); $crate::cloned!(1); }; (1) => { impl Made { const ONE: u8 = 1; } }; }
#[macro_export] macro_rules! defines { () => { macro_rules! inner { () => {} } }; }
#[macro_export] macro_rules! run { ($what:expr) => { $what; crate::other() }; }
"##;

const USER: &str = r##"
use echo::{Beside, Calling, Named, Rules, Spanned, same};

pub trait Name { fn name(&self) -> String; }
pub fn helper(_: u8) {}
pub fn other() -> u8 { 1 }

/// A \ "comment".
#[derive(Default, Named)]
#[named(here)]
#[cfg_attr(all(), derive(PartialEq))]
/** and a block */
pub struct Plain { /// of a field
    #[named] pub a: u8, #[cfg(any())] gone: u8, #[cfg(all())] stays: u8 }

#[derive(Named)]
#[same]
pub struct Above { a: u8 }

macro_rules! make { ($name:ident, $type:ty) => { #[derive(Named)] pub struct $name { a: $type } } }
make!(Made, Vec<u8>);
macro_rules! span { ($name:ident, $type:ty) => { #[derive(Spanned)] pub struct $name { a: $type } } }
span!(Short, u8);
span!(Long, Vec<u8>);

#[derive(Clone, Beside)]
#[repr(u8)]
pub enum Ways<'a, #[cfg(any())] Gone, #[cfg(all())] T: 'a, const N: usize = 1> {
    #[cfg(any())] No,
    #[help(a = "b\u{41}", r"c", 1.0e3, 'd', b'e', c"f")] One { #[cfg_attr(all(), help)] #[cfg(any())] a: u8, b: &'a T },
    #[cfg(all())] Two(#[cfg(any())] u8, [u8; N],),
    Three = 1 << 2,
    #[cfg(any())] Last,
}

#[cfg_attr(all(), derive(Beside), help)]
#[derive(Clone, Copy)]
pub(crate) union Both where u8: Copy { #[cfg(any())] no: u8, r#type: u8, b: <u8 as std::ops::Add<u8>>::Output }

#[derive(Calling)]
pub struct Caller;

pub fn body() {
    #[derive(Named)] struct Local;
}

#[derive(Named)]
pub struct Split { #[cfg(test)] a: u8 }

#[same]
#[derive(Named)]
pub struct Below;

#[derive(Rules)]
pub struct Late;

pub mod one { #[derive(echo::Counted)] pub struct Same; }
pub mod two { #[derive(echo::Counted)] pub struct Same; }
"##;

struct Workspace {
    _folder: TempDir,
    root: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let root = fs::canonicalize(folder.path()).expect("a folder");
        let made = Self {
            _folder: folder,
            root,
        };
        let package = |name: &str, more: &str| {
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{more}")
        };
        made.write(
            "Cargo.toml",
            "[workspace]\nmembers = [\"echo\", \"tools\", \"user\"]\nresolver = \"2\"\n",
        );
        made.write(
            "rust-toolchain.toml",
            "[toolchain]\nchannel = \"1.101.0\"\n",
        );
        made.write(
            "echo/Cargo.toml",
            &package("echo", "[lib]\nproc-macro = true\n"),
        );
        made.write("echo/src/lib.rs", MACROS);
        made.write("tools/Cargo.toml", &package("tools", ""));
        made.write("tools/src/lib.rs", TOOLS);
        // Cargo leaves the program out when it builds the tests.
        let needs = "[dependencies]\necho = { path = \"../echo\" }\ntools = { path = \"../tools\" }\n\
            [[bin]]\nname = \"alone\"\ntest = false\n";
        let alone = "trait Name { fn name(&self) -> String; }\nfn other() {}\nfn main() {}\n\
            #[derive(echo::Beside)] struct Alone;\n";
        made.write("user/src/bin/alone.rs", alone);
        made.write("user/Cargo.toml", &package("user", needs));
        made.write("user/src/lib.rs", USER);
        // All build scripts have one name
        for folder in ["echo", "user"] {
            made.write(&format!("{folder}/build.rs"), "fn main() {}\n");
        }
        made
    }

    fn write(&self, file: &str, text: &str) {
        let file = self.root.join(file);
        fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        fs::write(file, text).expect("a file");
    }

    fn record(&self) {
        let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .arg("record-macros")
            .current_dir(&self.root)
            .env("CARGO_NET_OFFLINE", "true")
            .env_remove("CARGO_TARGET_DIR")
            .output()
            .expect("the program runs");
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{text}");
    }

    fn read(&self) -> ParserOutput {
        try_run_phases_and_merge(&self.root.join("user")).expect("it parses")
    }
}

/// For each derive of `echo`, by the name of its item: the functions of the package that the code it made runs, or why that is
/// not known.
fn derives(output: &ParserOutput) -> BTreeMap<String, String> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let bodies = resolve_types_and_bodies(graph, &output.module_trees);
    let bodies = bodies.expect("bodies").1.bodies;
    let functions = graph.functions().iter();
    let functions: BTreeMap<_, _> = functions
        .map(|node| (AnyNodeId::from(node.id), node.name.clone()))
        .collect();
    let mut all = BTreeMap::new();
    for call in graph.macro_calls() {
        let name = call.path.last().expect("a name");
        let Some(on) = call.place.derives_on() else {
            continue;
        };
        if !["Named", "Beside", "Spanned", "Calling", "Rules", "Counted"].contains(&name.as_str()) {
            continue;
        }
        let mut types = graph.defined_types().iter();
        let item = types.find(|node| node.any_id() == AnyNodeId::from(on));
        let item = item.expect("the item").name().to_string();
        let text = match &call.outcome {
            CallOutcome::Gap(CallGap::Procedural { .. }) => "no record".to_string(),
            CallOutcome::Gap(why) => why.to_string(),
            outcome => {
                assert_eq!(*outcome, CallOutcome::Expanded);
                let mut impls = graph.impls().iter();
                let made = impls.find(|node| node.span.call() == Some(call.id));
                let made = made.expect("the impl");
                assert_eq!(made.derived_by, Some(DerivedBy::Recorded));
                let owner = AnyNodeId::from(made.methods[0].id);
                let mut codes = bodies.iter();
                let code = codes.find(|it| AnyNodeId::from(it.owner) == owner);
                let uses = &code.expect("its code is read").uses;
                let leads = uses.iter().flat_map(|one| match &one.leads {
                    Answer::All(found) => found,
                    Answer::AtLeast(more) => &more.found,
                });
                let leads = leads.filter_map(|lead| match lead.to {
                    LeadTo::Item(id) => functions.get(&AnyNodeId::from(id)).cloned(),
                    _ => None,
                });
                format!("runs {}", leads.collect::<Vec<_>>().join(", "))
            }
        };
        all.entry(item)
            .and_modify(|known| assert_eq!(*known, text))
            .or_insert(text);
    }
    all
}

/// `expected`: for some items, what is not as it was.
#[track_caller]
fn assert_derives(workspace: &Workspace, expected: &[(&str, &str)]) {
    const BOTH: &str = "runs helper, other";
    let mut all = BTreeMap::from([
        ("Above", BOTH),
        ("Made", BOTH),
        ("Plain", BOTH),
        ("Local", BOTH),
        ("Ways", "runs other"),
        ("Alone", "runs other"),
        ("Short", "runs other"),
        ("Long", "runs other"),
        ("Both", "runs other"),
        ("Caller", "runs other, helper"),
        // The macro gets another item in the tests.
        ("Split", "no record"),
        // It gets what `#[same]` made, and nobody has read that.
        ("Below", "no record"),
        (
            "Late",
            "the derive makes no impl: its record cannot be read: it makes a macro or a call of one, which is known too late",
        ),
        (
            "Same",
            "the derive makes no impl: `Counted` of `echo 0.1.0` made two things out of this item",
        ),
    ]);
    all.extend(expected.iter().copied());
    let found = derives(&workspace.read());
    let found: BTreeMap<_, _> = found
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    assert_eq!(found, all);
}

#[track_caller]
fn assert_no_record(workspace: &Workspace) {
    let found = derives(&workspace.read());
    assert_eq!(found.len(), 14);
    assert!(found.values().all(|it| it == "no record"), "{found:?}");
}

/// The calls in the place of an item are expanded too, and what they make is read. Only a macro comes too late.
#[test]
fn a_call_in_what_a_derive_made_is_expanded() {
    let workspace = Workspace::new();
    workspace.record();
    let output = workspace.read();
    let graph = output.merged_graph.as_ref().expect("a graph");
    let calls = graph.macro_calls().iter();
    let calls = calls.filter(|call| matches!(call.place, CallPlace::Items(_)));
    let calls: BTreeMap<_, _> = calls
        .filter(|call| !["make", "span"].contains(&call.path[0].as_str()))
        .map(|call| {
            let outcome = match &call.outcome {
                CallOutcome::Gap(why) => why.to_string(),
                outcome => outcome.kind_str().to_string(),
            };
            (call.path.join("::"), outcome)
        })
        .collect();
    let late = "what the macro makes is not a list of items: it makes the macro `inner`, which is known too late";
    let expected = [
        ("$crate::cloned", "Expanded"),
        ("_tools::defines", late),
        ("_tools::nothing", "Expanded"),
        ("early", "Expanded"),
    ];
    let expected = expected.map(|(path, outcome)| (path.to_string(), outcome.to_string()));
    assert_eq!(calls, BTreeMap::from(expected));
    // The item, its derive and the impl that the inner call made
    let mut types = graph.defined_types().iter();
    let made = types.find(|node| node.name() == "Made");
    let made = made.expect("the item").any_id();
    let mut derives = graph.macro_calls().iter().filter(|call| {
        let on = call.place.derives_on();
        on.is_some_and(|on| AnyNodeId::from(on) == made)
    });
    let clone = derives.next().expect("its derive");
    assert_eq!(
        (&clone.outcome, derives.count()),
        (&CallOutcome::Expanded, 0)
    );
    let mut consts = graph.impls().iter().flat_map(|node| &node.assoc_consts);
    assert!(consts.any(|node| node.name == "ONE"));
}

#[test]
fn what_a_derive_made_is_read_as_long_as_nothing_has_changed() {
    let workspace = Workspace::new();
    assert_no_record(&workspace);
    workspace.record();
    assert_derives(&workspace, &[]);

    // An edit of one item
    let edited = USER.replace("Above { a: u8 }", "Above { a: u16 }");
    workspace.write("user/src/lib.rs", &edited);
    assert_derives(&workspace, &[("Above", "no record")]);
    workspace.write("user/src/lib.rs", USER);

    // Something that decides what the macros are or which ones there are
    for file in [
        "echo/src/lib.rs",
        "echo/src/new.rs",
        "echo/Cargo.toml",
        "user/Cargo.toml",
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        ".cargo/config.toml",
    ] {
        let path = workspace.root.join(file);
        let before = fs::read_to_string(&path).ok();
        workspace.write(
            file,
            &format!("{}\n", before.as_deref().unwrap_or_default()),
        );
        assert_no_record(&workspace);
        match before {
            Some(before) => workspace.write(file, &before),
            None => fs::remove_file(path).expect("it was written"),
        }
        assert_derives(&workspace, &[]);
    }

    // The record itself
    let record = "target/ploke-macros/user-0.1.0.calls";
    let before = fs::read_to_string(workspace.root.join(record)).expect("the record");
    workspace.write(record, &before.replace("other", "helper"));
    assert_no_record(&workspace);
    workspace.write(record, &before);
    assert_derives(&workspace, &[]);

    // Another build says the same
    workspace.write("user/src/lib.rs", &format!("{USER}\n// more\n"));
    workspace.record();
    let after = fs::read_to_string(workspace.root.join(record)).expect("the record");
    assert_eq!(after, before);

    // Cargo sees an edit of the file that it did not compile itself, since a copy stood in for it
    let edited = MACROS.replace("crate::helper(it.0); ", "");
    assert_ne!(edited, MACROS);
    workspace.write("echo/src/lib.rs", &edited);
    workspace.record();
    let others = ["Above", "Made", "Plain", "Local"].map(|name| (name, "runs other"));
    assert_derives(&workspace, &others);
}

/// Cargo starts the program in the place of rustc. It compiles a package with macros only if the permit names it.
#[test]
fn a_macro_without_a_permit_does_not_run() {
    const NAME: [&str; 2] = ["-C", "extra-filename=-1"];
    let workspace = Workspace::new();
    let compile = |permit: &str, name: &[&str]| {
        workspace.write("work/permit", permit);
        let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["rustc", "--crate-name", "echo", "--edition=2021"])
            .args(["--crate-type", "proc-macro", "--emit=dep-info,metadata"])
            .args(["--extern", "proc_macro", "--out-dir", "work"])
            .args(name)
            .arg("echo/src/lib.rs")
            .current_dir(&workspace.root)
            .env("PLOKE_RECORD_MACROS", workspace.root.join("work"))
            .env("CARGO_PKG_NAME", "echo")
            .env("CARGO_PKG_VERSION", "0.1.0")
            .env("CARGO_MANIFEST_DIR", workspace.root.join("echo"))
            .output()
            .expect("the program runs");
        let text = String::from_utf8_lossy(&output.stderr).into_owned();
        (output.status.success(), text)
    };
    let (done, text) = compile("echo 0.2.0\nother 0.1.0\n", &NAME);
    let refused = "no permit to run the macros of echo 0.1.0";
    assert!(!done && text.contains(refused), "{text}");
    assert!(!workspace.root.join("work/macros").exists());
    let (done, text) = compile("echo 0.1.0\n", &[]);
    assert!(!done && text.contains("no name of its own"), "{text}");
    let (done, text) = compile("echo 0.1.0\n", &NAME);
    assert!(done, "{text}");
}
