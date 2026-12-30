//! Files and targets that are odd but right, and errors that name their file. rustc or Cargo judges each package too.

use std::path::Path;
use std::process::Command;

use itertools::Itertools as _;
use ploke_error::DiagnosticInfo as _;
use syn_parser::error::SynParserError;
use syn_parser::parser::nodes::GraphNode as _;
use syn_parser::parser::nodes::{CallOutcome, ItemSpan, MacroCall, UnreadCause};
use syn_parser::{GraphAccess, ParsedCodeGraph, try_run_phases_and_merge};

const EDITIONS: [&str; 2] = ["2015", "2021"];

struct Package {
    folder: tempfile::TempDir,
    edition: &'static str,
}

impl Package {
    fn new(edition: &'static str, files: &[(&str, &[u8])]) -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let package = Self { folder, edition };
        let manifest =
            format!("[package]\nname = \"odd\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
        package.write("Cargo.toml", manifest.as_bytes());
        for (file, bytes) in files {
            package.write(file, bytes);
        }
        package
    }

    fn write(&self, file: &str, bytes: &[u8]) {
        let file = self.path().join(file);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        std::fs::write(file, bytes).expect("a file");
    }

    fn path(&self) -> &Path {
        self.folder.path()
    }

    /// The errors of rustc for `src/lib.rs`, empty if it takes the package.
    fn rustc(&self) -> String {
        let output = Command::new("rustc")
            .args(["--crate-type=lib", "--emit=metadata", "--cap-lints=allow"])
            .arg(format!("--edition={}", self.edition))
            .arg("--out-dir")
            .arg(self.path().join("out"))
            .arg(self.path().join("src/lib.rs"))
            .output()
            .expect("rustc runs");
        let errors = String::from_utf8_lossy(&output.stderr).into_owned();
        assert_eq!(output.status.success(), errors.is_empty(), "{errors}");
        errors
    }

    /// rustc stops at the first file with an error, so this asks it about each line of `src/lib.rs` alone.
    fn check_error_of_each(&self, lines: &[(&str, &str)]) {
        for (line, file) in lines {
            self.write("src/lib.rs", line.as_bytes());
            let errors = self.rustc();
            let file = self.path().join("src").join(file).display().to_string();
            assert!(
                errors.contains(&file),
                "edition {}, {file}: {errors}",
                self.edition
            );
        }
    }

    fn parse(&self) -> ParsedCodeGraph {
        let mut output = try_run_phases_and_merge(self.path())
            .unwrap_or_else(|error| panic!("edition {}: {error}", self.edition));
        output.extract_merged_graph().expect("a graph")
    }

    /// The files that the error names. Each has its error in the first line.
    fn broken(&self) -> Vec<String> {
        let error = try_run_phases_and_merge(self.path()).map(|_| ());
        let error = error.expect_err("a module does not parse");
        let (SynParserError::PartialParsing { errors, .. }
        | SynParserError::MultipleErrors(errors)) = &error
        else {
            panic!("edition {}: {error:?}", self.edition);
        };
        let text = error.to_string();
        let file = |error: &SynParserError| {
            let path = error.diagnostic_source_path().expect("the file");
            // A file that is not UTF-8 has no lines.
            let place = match path.ends_with("latin.rs") {
                true => path.display().to_string(),
                false => format!("{}:1)", path.display()),
            };
            assert!(text.contains(&place), "{place}: {text}");
            let path = path.strip_prefix(self.path()).expect("in the package");
            path.display().to_string()
        };
        errors.iter().map(file).sorted().collect()
    }
}

fn functions(graph: &ParsedCodeGraph) -> Vec<&str> {
    let names = graph.functions().iter().map(|node| node.name());
    names.sorted().collect()
}

fn unused(graph: &ParsedCodeGraph) -> Vec<String> {
    let files = graph.unused_files().into_iter();
    let names = files.map(|file| file.path.file_name().unwrap().display().to_string());
    names.collect()
}

/// rustc reads a file because of a `mod` line, not because of its folder.
#[test]
fn a_file_that_is_no_module_does_not_have_to_be_a_list_of_items() {
    for edition in EDITIONS {
        let package = Package::new(
            edition,
            &[
                (
                    "src/lib.rs",
                    b"pub static TABLE: [u8; 2] = include!(\"table.rs\");\npub fn kept() {}\n\
                      #[cfg(any())] mod switched_off;\nmod part;\n",
                ),
                ("src/table.rs", b"[1, 2]\n"),
                ("src/part/template.rs", b"pub fn {{name}}() { .. }\n"),
                ("src/part.rs", b"pub fn in_part() {}\n"),
                ("src/switched_off.rs", b"fn later( {}\n"),
                ("src/latin.rs", b"// caf\xe9\npub fn latin() {}\n"),
                ("src/fine.rs", b"pub fn in_no_module() {}\n"),
            ],
        );
        assert_eq!(package.rustc(), "", "edition {edition}");
        let graph = package.parse();
        assert_eq!(functions(&graph), ["in_part", "kept"]);
        assert_eq!(
            unused(&graph),
            ["latin.rs", "template.rs", "switched_off.rs", "table.rs"]
        );
    }
}

/// Also if an `include!` or a macro leads to them, and all of them, so that they can be repaired in one go.
#[test]
fn every_module_that_does_not_parse_is_named() {
    for edition in EDITIONS {
        let made = "macro_rules! module { ($name:ident) => { mod $name; } } module!(made);\n";
        let lines = [
            ("mod first;\n", "first.rs"),
            ("mod good;\n", "good/below.rs"),
            ("mod latin;\n", "latin.rs"),
            ("include!(\"parts/list.rs\");\n", "parts/listed.rs"),
            (made, "made.rs"),
        ];
        let package = Package::new(
            edition,
            &[
                ("src/lib.rs", lines.map(|line| line.0).concat().as_bytes()),
                ("src/first.rs", b"fn first( {}\n"),
                ("src/good.rs", b"mod below;\n"),
                ("src/good/below.rs", b"fn below( {}\n"),
                ("src/latin.rs", b"// caf\xe9\n"),
                ("src/parts/list.rs", b"mod listed;\n"),
                ("src/parts/listed.rs", b"fn listed( {}\n"),
                ("src/made.rs", b"fn made( {}\n"),
                ("src/unused.rs", b"fn unused( {}\n"),
            ],
        );
        let expected = [
            "src/first.rs",
            "src/good/below.rs",
            "src/latin.rs",
            "src/made.rs",
            "src/parts/listed.rs",
        ];
        assert_eq!(package.broken(), expected, "edition {edition}");
        package.check_error_of_each(&lines);
    }
}

/// A program needs its own files, and a test only itself.
#[test]
fn a_program_names_the_files_that_it_needs() {
    let package = Package::new(
        "2021",
        &[
            ("src/lib.rs", b"pub fn kept() {}\n"),
            (
                "src/bin/my-tool.rs",
                b"#[path = \"../tool.rs\"] mod tool;\nfn main() {}\n",
            ),
            ("src/tool.rs", b"fn tool( {}\n"),
            (
                "tests/it.rs",
                b"#[path = \"../src/for_tests.rs\"] mod helper;\n",
            ),
            ("src/for_tests.rs", b"fn helper( {}\n"),
        ],
    );
    assert_eq!(package.broken(), ["src/tool.rs"]);
    package.write("src/tool.rs", b"fn tool() {}\n");
    let graph = package.parse();
    assert_eq!(functions(&graph), ["kept", "main", "tool"]);
    let [skipped] = &graph.skipped_targets[..] else {
        panic!("{:?}", graph.skipped_targets);
    };
    assert!(skipped.root.ends_with("tests/it.rs"));
    assert!(skipped.error.to_string().contains("for_tests.rs"));
}

/// Paths start at the folder of the included file, as if it were a `mod.rs`.
#[test]
fn a_module_in_an_included_file_is_found_beside_that_file() {
    for edition in EDITIONS {
        let package = Package::new(
            edition,
            &[
                (
                    "src/lib.rs",
                    b"mod around;\npub mod plain { pub fn in_lib() {} }\n",
                ),
                (
                    "src/around.rs",
                    b"mod inner { include!(\"parts/list.rs\"); mod own; }\n",
                ),
                ("src/around/inner/own.rs", b"pub fn own() {}\n"),
                (
                    "src/parts/list.rs",
                    b"mod plain;\nmod outer { mod beside; #[path = \"x.rs\"] mod renamed; }\n\
                      #[path = \"named.rs\"] mod by_path;\ninclude!(\"deep/more.rs\");\n\
                      macro_rules! module { ($name:ident) => { mod $name; } }\nmodule!(made);\n\
                      #[macro_use] mod macros;\nfrom_module! {}\n",
                ),
                ("src/parts/plain.rs", b"mod below;\npub fn plain() {}\n"),
                ("src/parts/plain/below.rs", b"pub fn below() {}\n"),
                ("src/parts/outer/beside.rs", b"pub fn beside() {}\n"),
                ("src/parts/outer/x.rs", b"pub fn renamed() {}\n"),
                ("src/parts/named.rs", b"mod under;\npub fn by_path() {}\n"),
                ("src/parts/under.rs", b"pub fn under() {}\n"),
                ("src/parts/deep/more.rs", b"mod last;\n"),
                ("src/parts/deep/last/mod.rs", b"pub fn last() {}\n"),
                ("src/parts/made.rs", b"pub fn made() {}\n"),
                (
                    "src/parts/macros.rs",
                    b"macro_rules! from_module { () => { pub fn by_macro() {} } }\n",
                ),
                // Where a path would lead that starts at the file with the call.
                ("src/around/inner/plain.rs", b"pub fn wrong() {}\n"),
                ("src/parts/list/plain.rs", b"pub fn wrong() {}\n"),
            ],
        );
        assert_eq!(package.rustc(), "", "edition {edition}");
        let graph = package.parse();
        let expected = [
            "below", "beside", "by_macro", "by_path", "in_lib", "last", "made", "own", "plain",
            "renamed", "under",
        ];
        assert_eq!(functions(&graph), expected, "edition {edition}");
        assert!(graph.unread_items().is_empty());
        let last = graph.modules().iter().find(|module| {
            let file = module.file_path();
            file.is_some_and(|file| file.ends_with("deep/last/mod.rs"))
        });
        let path = last.expect("the file").path.join("::");
        assert_eq!(path, "crate::around::inner::last", "edition {edition}");
    }
}

/// Also in an included file: without the `cfg`, rustc refuses each of these, and ploke lists the missing one.
#[test]
fn a_module_that_is_switched_off_needs_no_file() {
    for edition in EDITIONS {
        let lists = [
            ("src/list.rs", "#[path = \"gone.rs\"] mod gone;", false),
            ("parts/list.rs", "mod broken;", true),
        ];
        for (file, module, is_refused) in lists {
            let package = |cfg: &str| {
                let list = format!("{cfg}{module}\npub fn listed() {{}}\n");
                let library = format!("include!(\"../{file}\");\n");
                let files: [(&str, &[u8]); 3] = [
                    ("src/lib.rs", library.as_bytes()),
                    (file, list.as_bytes()),
                    ("parts/broken.rs", b"fn broken( {}\n"),
                ];
                Package::new(edition, &files)
            };
            let off = package("#[cfg(any())] ");
            assert_eq!(off.rustc(), "", "edition {edition}");
            assert_eq!(functions(&off.parse()), ["listed"], "edition {edition}");
            let on = package("");
            assert_ne!(on.rustc(), "", "edition {edition}");
            match is_refused {
                true => assert!(try_run_phases_and_merge(on.path()).is_err()),
                false => assert_eq!(on.parse().unread_items().len(), 1, "edition {edition}"),
            }
        }
    }
}

/// For rustc a missing file is an error, wherever it should be. Here it costs that module, and the user is told.
#[test]
fn a_missing_file_is_listed_with_its_name() {
    for edition in EDITIONS {
        let lines = [
            ("#[path = \"gone.rs\"] mod inside;\n", "gone.rs"),
            (
                "#[path = \"../../gone.rs\"] mod outside;\n",
                "../../gone.rs",
            ),
            ("mod plain;\n", "plain.rs"),
            ("include!(\"parts/list.rs\");\n", "parts/listed.rs"),
            ("pub fn kept() {}\n", ""),
        ];
        let package = Package::new(
            edition,
            &[
                ("src/lib.rs", lines.map(|line| line.0).concat().as_bytes()),
                ("src/parts/list.rs", b"mod listed;\n"),
            ],
        );
        let graph = package.parse();
        assert_eq!(functions(&graph), ["kept"], "edition {edition}");
        let causes = graph.unread_items().iter().map(|item| match &item.cause {
            UnreadCause::NoFile(_) => {
                let text = item.cause.to_string();
                text.trim_start_matches("the package has no file for it ")
                    .to_string()
            }
            other => panic!("{other}"),
        });
        assert_eq!(
            causes.sorted().collect::<Vec<_>>(),
            [
                "(`../gone.rs`)",
                "(`src/gone.rs`)",
                "(`src/parts/listed.rs` or `src/parts/listed/mod.rs`)",
                "(`src/plain.rs` or `src/plain/mod.rs`)",
            ],
            "edition {edition}"
        );
        package.check_error_of_each(&lines[..4]);
    }
}

/// Only edition 2015 has them, and `syn` 1 does not read them.
#[test]
fn parameters_without_a_name_do_not_cost_the_file() {
    let text = "\u{feff}#!/usr/bin/env run\n/// Adds.\npub trait Add {\n    /// One word.\n    fn add(&mut self, Self, &u8) -> u8;\n}\n\
                pub fn after() {}\n";
    let package = Package::new("2015", &[("src/lib.rs", text.as_bytes())]);
    assert_eq!(package.rustc(), "");
    let graph = package.parse();
    let [add] = graph.traits() else {
        panic!("{:?}", graph.traits());
    };
    let method = &add.methods[0];
    assert_eq!(method.docstring.as_deref(), Some("One word."));
    let names = method.parameters.iter().map(|node| node.name.as_deref());
    assert_eq!(names.collect::<Vec<_>>(), [Some("self"), None, None]);
    let code = |span: ItemSpan| &text[span.written().expect("in the file")];
    assert!(code(method.span).ends_with("fn add(&mut self, Self, &u8) -> u8;"));
    assert_eq!(code(graph.functions()[0].span), "pub fn after() {}");

    let package = Package::new("2021", &[("src/lib.rs", text.as_bytes())]);
    assert!(package.rustc().contains("src/lib.rs:5:"));
    let error = try_run_phases_and_merge(package.path()).map(|_| ());
    let error = error.expect_err("not in this edition").to_string();
    assert!(error.contains("src/lib.rs:5)"), "{error}");
}

/// An empty file, a byte order mark, a `#!` line, `\r\n`, names with `-` and links on disk.
#[test]
fn unusual_but_valid_files_are_read() {
    for edition in EDITIONS {
        let package = Package::new(
            edition,
            &[
                (
                    "src/lib.rs",
                    b"\xef\xbb\xbf#!/usr/bin/env it's a script\r\n#[path = \"with-dash.rs\"] mod with_dash;\r\n\
                      mod empty;\r\nmod mark;\r\nmod attribute;\r\ninclude!(\"list.rs\");\r\ninclude!(\"value.rs\");\r\n\
                      mod linked;\r\nmod link;\r\n/// One.\r\n/// Two.\r\npub fn docs() {}\r\n\
                      pub const TEXT: &str = \"a\r\nb\";\r\n",
                ),
                ("src/with-dash.rs", b"pub fn with_dash() {}"),
                ("src/empty.rs", b""),
                ("src/mark.rs", b"\xef\xbb\xbf"),
                ("src/attribute.rs", b"#! [allow(dead_code)]\npub fn attribute() {}\n"),
                (
                    "src/list.rs",
                    b"\xef\xbb\xbf#!/usr/bin/env it's a script\npub fn in_list() {}\n",
                ),
                ("src/value.rs", b"\npub fn in_value() {}\n"),
                ("elsewhere/linked/mod.rs", b"mod deep;\npub fn linked() {}\n"),
                ("elsewhere/linked/deep.rs", b"pub fn deep() {}\n"),
                ("elsewhere/file.rs", b"pub fn link() {}\n"),
            ],
        );
        #[cfg(unix)]
        for (target, link) in [
            ("../elsewhere/linked", "src/linked"),
            ("../elsewhere/file.rs", "src/link.rs"),
            ("no-such-file.rs", "src/dangling.rs"),
            (".", "src/loop"),
        ] {
            std::os::unix::fs::symlink(target, package.path().join(link)).expect("a link");
        }
        assert_eq!(package.rustc(), "", "edition {edition}");
        let graph = package.parse();
        let expected = [
            "attribute",
            "deep",
            "docs",
            "in_list",
            "in_value",
            "link",
            "linked",
            "with_dash",
        ];
        assert_eq!(functions(&graph), expected, "edition {edition}");
        let docs = graph.functions().iter().find(|node| node.name == "docs");
        let docs = docs.and_then(|node| node.docstring.as_deref());
        assert_eq!(docs, Some("One.\nTwo."), "edition {edition}");
        assert!(unused(&graph).is_empty());
        assert!(graph.unread_items().is_empty());
    }
}

const HEAD: &str = "[package]\nname = \"odd\"\nversion = \"0.1.0\"\n";

/// What Cargo says about all targets of the package, warnings too, and whether it takes them.
fn cargo(package: &Package) -> (bool, String) {
    let output = Command::new("cargo")
        .args(["check", "--all-targets", "--offline", "--target-dir"])
        .arg(package.path().join("out"))
        .current_dir(package.path())
        .output()
        .expect("cargo runs");
    let text = String::from_utf8_lossy(&output.stderr).into_owned();
    (output.status.success(), text)
}

/// The links of the target with this root file, and the names of all functions.
fn links_and_functions(package: &Package, root: &str) -> (Vec<String>, Vec<String>) {
    let output = try_run_phases_and_merge(package.path());
    let mut output = output.unwrap_or_else(|error| panic!("{error}"));
    let graph = output.extract_merged_graph().expect("a graph");
    let trees = output.extract_module_trees();
    let tree = trees.iter().find(|tree| {
        let module = &tree.modules()[&tree.root()];
        module.file_path() == Some(&package.path().join(root))
    });
    let links = tree.expect("the target").tree_relations().iter();
    // The folder of a package is not in its IDs.
    let links = links.map(|link| format!("{:?}", link.rel()));
    let functions = functions(&graph).into_iter().map(str::to_string);
    (links.sorted().collect(), functions.collect())
}

/// Cargo calls it deprecated, but builds each target with the edition that its table has.
#[test]
fn a_target_has_the_edition_of_its_table() {
    // Each line needs edition 2015.
    let old: [(&str, &[u8]); 2] = [
        (
            "src/lib.rs",
            b"pub mod old;\npub fn async() {}\npub trait Tt { fn anon(u8); }\npub fn rooted(_: ::Thing) {}\n\
              pub struct Thing;\nmacro_rules! rooted { () => { mod made { use Thing; } } }\nrooted!();\n",
        ),
        ("src/old.rs", b"use Thing;\npub fn await(_: Thing) {}\n"),
    ];
    // These need a later one.
    let new: [(&str, &[u8]); 2] = [
        ("src/main.rs", b"mod new;\nfn main() { new::waits(); }\n"),
        (
            "src/new.rs",
            b"mod part { pub struct Part; }\nuse part::Part;\npub async fn waits() -> Part { Part }\n",
        ),
    ];
    let manifest = |package: &str, tables: &str| format!("{HEAD}edition = \"{package}\"\n{tables}");
    let with = |manifest: String, files: &[(&str, &[u8])]| {
        let package = Package::new("2021", files);
        package.write("Cargo.toml", manifest.as_bytes());
        let (is_right, text) = cargo(&package);
        assert!(is_right, "{manifest}{text}");
        package
    };
    let only_old = with(manifest("2015", ""), &old);
    let only_old = links_and_functions(&only_old, "src/lib.rs");
    let only_new = with(manifest("2021", ""), &new);
    let only_new = links_and_functions(&only_new, "src/main.rs");

    let table = "[lib]\nedition = \"2015\"\n";
    let package = with(manifest("2021", table), &old);
    assert_eq!(links_and_functions(&package, "src/lib.rs"), only_old);

    let bin = "[[bin]]\nname = \"odd\"\npath = \"src/main.rs\"\nedition = \"2021\"\n";
    for manifest in [manifest("2021", table), manifest("2015", bin)] {
        let package = with(manifest.clone(), &[old, new].concat());
        let (links, functions) = links_and_functions(&package, "src/lib.rs");
        assert_eq!(links, only_old.0, "{manifest}");
        let both = [&only_old.1[..], &only_new.1].concat();
        assert_eq!(functions, both.into_iter().sorted().collect::<Vec<_>>());
        assert_eq!(
            links_and_functions(&package, "src/main.rs").0,
            only_new.0,
            "{manifest}"
        );
    }
}

/// Cargo refuses each of these.
#[test]
fn a_target_without_its_file_is_named() {
    let files: [(&str, &[u8]); 1] = [("src/lib.rs", b"pub fn kept() {}\n")];
    let with = |table: &str| {
        let package = Package::new("2021", &files);
        package.write(
            "Cargo.toml",
            format!("{HEAD}edition = \"2021\"\n{table}").as_bytes(),
        );
        let (is_right, text) = cargo(&package);
        assert!(!is_right && text.contains("not_there"), "{text}");
        package
    };
    for kind in ["[lib]", "[[bin]]\nname = \"tool\""] {
        let package = with(&format!("{kind}\npath = \"src/not_there.rs\"\n"));
        let error = try_run_phases_and_merge(package.path()).map(|_| ());
        let error = error.expect_err(kind).to_string();
        let file = package.path().join("src/not_there.rs");
        assert!(
            error.contains(&file.display().to_string()),
            "{kind}: {error}"
        );
    }
    for kind in ["test", "example", "bench"] {
        let package = with(&format!(
            "[[{kind}]]\nname = \"extra\"\npath = \"{kind}/not_there.rs\"\n"
        ));
        let graph = package.parse();
        assert_eq!(functions(&graph), ["kept"]);
        let [skipped] = &graph.skipped_targets[..] else {
            panic!("{kind}: {:?}", graph.skipped_targets);
        };
        assert_eq!(skipped.root, package.path().join(kind).join("not_there.rs"));
        let context = graph.crate_context().expect("a context");
        assert!(
            context.inputs_hash.is_some(),
            "a rescan can tell whether something changed"
        );
    }
}

/// Text of a macro or an included file is read as the text around it is.
#[test]
fn parameters_without_a_name_are_read_where_a_trait_is_made() {
    let lib = "macro_rules! whole { () => { pub trait Whole { fn whole(u8); } } }\nwhole!();\n\
        macro_rules! part { ($($t:tt)*) => { $($t)* } }\n\
        pub trait Outer { part! { fn part(&self, u8, b: u8); } }\n\
        include!(\"more.in\");\n\
        pub const N: u8 = { part! { trait Inner { fn inner(u8); } } 1 };\n";
    let more: &[u8] = b"pub trait Included { fn included(u8); }\n";
    let package = Package::new(
        "2015",
        &[("src/lib.rs", lib.as_bytes()), ("src/more.in", more)],
    );
    assert_eq!(package.rustc(), "");
    let mut output = try_run_phases_and_merge(package.path()).expect("parses");
    let graph = output.extract_merged_graph().expect("a graph");
    let gaps = graph
        .macro_calls()
        .iter()
        .filter(|call| call.outcome != CallOutcome::Expanded);
    assert_eq!(gaps.collect_vec(), Vec::<&MacroCall>::new());
    let methods = graph.traits().iter().flat_map(|node| {
        let methods = node.methods.iter();
        methods.map(|method| (method.name.as_str(), method.parameters.len()))
    });
    let expected = [("included", 1), ("inner", 1), ("part", 3), ("whole", 1)];
    assert_eq!(methods.sorted().collect_vec(), expected);
}
