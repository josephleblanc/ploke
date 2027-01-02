//! A name that a glob import of a package that is not read can bring too. rustc asks the glob imports of a module before
//! packages, the prelude and built-in types (`resolve_ident_in_scope_set_inner` in `rustc_resolve/src/ident.rs`), and a name
//! that a macro call made before them (`non_glob_decl` before `glob_decl` in the same file). So where such a path can have
//! the name, the item that another path leads to is not certain
//! ([design-names](../../../../docs/active/agents/2026-12-27_project-survey/design-names.md), rule 8).

use std::collections::BTreeSet;
use std::process::Command;

use tempfile::TempDir;

use super::links_between_packages::{index, outcomes_of, write};

/// `first` is used by `app` and `mid`, and is no member of the workspace, so it is not read. `door` has a macro call that
/// is not expanded beside its glob import.
fn workspace() -> TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    write(
        root,
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"door\", \"help\", \"ours\", \"mid\"]\nexclude = [\"first\"]\n",
    );
    let member = |name: &str, dependencies: &str, text: &str| {
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\n{dependencies}"
        );
        write(root, &format!("{name}/Cargo.toml"), &manifest);
        write(root, &format!("{name}/src/lib.rs"), text);
    };
    let first = "pub mod help { pub struct T; pub trait Tr { fn run(&self); } } pub struct Option<T>(T); pub struct T;";
    member("first", "", first);
    member(
        "help",
        "",
        "pub struct T; pub trait Tr { fn run(&self) {} }",
    );
    member("ours", "", "pub struct T; pub fn run() {}");
    member(
        "mid",
        "first = { path = \"../first\" }\n",
        "pub use first::*;\n",
    );
    member(
        "door",
        "ours = { path = \"../ours\" }\n",
        "pub use ours::*;\nother::make! {}\n",
    );
    let needs = "help = { path = \"../help\" }\nours = { path = \"../ours\" }\nfirst = { path = \"../first\" }\n\
                 mid = { path = \"../mid\" }\ndoor = { path = \"../door\" }\n";
    member("app", needs, APP);
    folder
}

const APP: &str = "
mod i { use first::*; pub fn f(x: help::T) {} pub fn g<X: help::Tr>(x: &X) {} pub fn h(x: Option<u8>) {} pub use help::T as U; }
mod j { use first::*; use ours::*; pub use T as V; pub type W = T; pub type Y = help::T; }
use mid::help::T as FromMid;
pub use door::run as R;
";

/// Where a glob import of a package that is not read can have the name, the item of another path is not certain: rustc takes
/// what the glob import brings. The same where a macro call in the module can have made the name. An import keeps the item of
/// the path that has one, as rustc refuses it if the other way has the name too
/// (`rustc_refuses_an_import_that_two_ways_can_have`).
#[test]
fn an_item_beside_a_glob_import_of_an_unread_package_is_not_certain() {
    let found = outcomes_of(&index(workspace().path()), "app");
    let row =
        |path: &str, kind: &str, to: &str| (path.to_string(), kind.to_string(), to.to_string());
    let expected = BTreeSet::from([
        // The glob imports.
        row("first", "Import", "NotStored first"),
        row("ours", "Import", "module crate"),
        // A type, a trait in a bound and the prelude beside `use first::*` in `i` (P12): `first` can have each name, and
        // rustc asks its glob import before the package `help` and the prelude.
        row("help::T", "Ordinary", "NotStored first"),
        row("help::Tr", "Trait", "NotStored first"),
        row("first::help::T", "Ordinary", "NotStored first"),
        row("first::help::Tr", "Trait", "NotStored first"),
        row("first::Option", "Ordinary", "MaybeFromGlob first"),
        row(
            "std::prelude::v1::Option",
            "Ordinary",
            "MaybeFromGlob first",
        ),
        row("first::u8", "Ordinary", "NotStored first"),
        row("std::primitive::u8", "Ordinary", "NotStored first"),
        // Two glob imports in `j`, one of them of `first` (P13).
        row("first::T", "Ordinary", "NotStored first"),
        row("ours::T", "Ordinary", "NotStored first"),
        row("ours::help::T", "Ordinary", "NotStored first"),
        // An import keeps the item of the path that has one: rustc refuses the other case.
        row("help::T", "Import", "struct crate::T"),
        row("first::T", "Import", "struct crate::T"),
        row("ours::T", "Import", "struct crate::T"),
        // Through the glob import of `first` in `mid`, the item is not known either.
        row("mid::help::T", "Import", "MaybeFromGlob first"),
        // A macro call in `door` can have made `run`, which comes before its glob import of `ours` (P14).
        row("door::run", "Import", "MaybeFromMacro door::run"),
    ]);
    let extra: Vec<_> = found.difference(&expected).collect();
    let missing: Vec<_> = expected.difference(&found).collect();
    assert!(
        extra.is_empty() && missing.is_empty(),
        "more than expected: {extra:#?}\nmissing: {missing:#?}"
    );
}

/// rustc refuses an import whose first word a glob import and a package both have (E0659), and one that two glob imports of
/// one module bring. So the item of the path that has one is right, or the program does not compile. A type beside such a
/// glob import is taken from it, and nothing is refused.
#[test]
fn rustc_refuses_an_import_that_two_ways_can_have() {
    let folder = tempfile::tempdir().expect("a folder");
    let rustc = |args: &[&str]| {
        let mut command = Command::new("rustc");
        command
            .args(["--edition=2021", "--crate-type=lib"])
            .args(args);
        command.arg("--out-dir").arg(folder.path());
        let done = command.output().expect("rustc runs");
        assert!(
            done.status.success(),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
    };
    let library = |name: &str, text: &str| {
        let file = folder.path().join(format!("{name}.rs"));
        std::fs::write(&file, text).expect("a file");
        rustc(&["--crate-name", name, file.to_str().expect("a path")]);
        format!(
            "--extern={name}={}",
            folder.path().join(format!("lib{name}.rlib")).display()
        )
    };
    let first = library(
        "first",
        "pub mod help { pub struct T; } pub struct T; pub fn value() {}",
    );
    let value = library("value", "pub fn help() {}");
    let help = library("help", "pub struct T;");
    let ours = library("ours", "pub struct T;");
    let compile = |name: &str, uses: &[&str], text: &str| {
        let file = folder.path().join(format!("{name}.rs"));
        std::fs::write(&file, text).expect("a file");
        let mut command = Command::new("rustc");
        command.args(["--edition=2021", "--crate-type=lib", "--emit=metadata"]);
        command
            .args(uses)
            .arg(&file)
            .arg("--out-dir")
            .arg(folder.path());
        let done = command.output().expect("rustc runs");
        String::from_utf8_lossy(&done.stderr).into_owned()
    };
    let import = "mod i { use first::*; pub use help::T as U; }";
    let said = compile("import", &[&first, &help], import);
    assert!(
        said.contains("`help` is ambiguous") && said.contains("E0659"),
        "{said}"
    );
    let two = "mod j { use first::*; use ours::*; pub use T as V; }";
    let both = compile("two", &[&first, &ours], two);
    assert!(
        both.contains("`T` is ambiguous") && both.contains("E0659"),
        "{both}"
    );
    // The glob import brings the name as a value only: the import is that of the package.
    let quiet = compile(
        "value",
        &[&value, &help],
        "mod i { use value::*; pub use help::T as U; }",
    );
    assert!(!quiet.contains("E0659"), "{quiet}");
    // A type beside the glob import: taken from it, and not refused. So ploke has to leave it open.
    let type_ = compile(
        "type",
        &[&first, &help],
        "mod i { use first::*; pub fn f(x: help::T) {} }",
    );
    assert!(
        !type_.contains("E0659") && !type_.contains("error"),
        "{type_}"
    );
}
