//! A toolchain that is small enough to be read in each test, with the files that a real one has. Only for tests.

use std::path::{Path, PathBuf};

use super::{Compiler, LINKED, StdSource, library::entry, md5};

/// Items as they are declared in the standard library.
pub const PACKAGES: [(&str, &str); 5] = [
    (
        "core",
        include_str!("../../resolve/impls/known/small/core.rs"),
    ),
    (
        "alloc",
        include_str!("../../resolve/impls/known/small/alloc.rs"),
    ),
    (
        "libc",
        include_str!("../../resolve/impls/known/small/libc.rs"),
    ),
    (
        "hashbrown",
        include_str!("../../resolve/impls/known/small/hashbrown.rs"),
    ),
    (
        "std",
        include_str!("../../resolve/impls/known/small/std.rs"),
    ),
];

/// What the rustc of [`toolchain`] prints for `-vV`, and Cargo keeps after a build with it.
pub const SAID: &str = "rustc 1.101.0 (abc 2026-12-22)\nbinary: rustc\ncommit-hash: abc\nhost: x86_64-unknown-linux-gnu\nrelease: 1.101.0\n";

/// Writes a toolchain into `rustup`, the folder of rustup. Its rustc is a script that only answers what ploke asks. Returns
/// the folder of the source, which is missing if somebody deletes it.
#[cfg(unix)]
pub fn toolchain(rustup: &Path, name: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;

    let root = rustup.join("toolchains").join(name);
    let library = root.join("lib/rustlib/src/rust/library");
    let libraries = root.join("lib/rustlib/x86_64-unknown-linux-gnu/lib");
    for folder in [&library, &libraries, &root.join("bin")] {
        std::fs::create_dir_all(folder).expect("a folder");
    }
    let Compiler { set, declared, .. } = write(&library, &libraries, &PACKAGES).compiler;
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n-vV) printf '%s' '{SAID}';;\n--print=sysroot) echo '{}';;\n\
        *--print=cfg) printf '%s' '{set}';;\n*--print=check-cfg*) printf '%s' '{declared}';;\n*) exit 1;;\nesac\n",
        root.display()
    );
    let rustc = root.join("bin/rustc");
    std::fs::write(&rustc, script).expect("a file");
    std::fs::set_permissions(&rustc, std::fs::Permissions::from_mode(0o755)).expect("a program");
    library
}

/// As Cargo leaves the folder of a package after a build with a rustc that prints `said`.
pub fn build(package: &Path, said: &str) {
    let info = serde_json::json!({ "outputs": {
        "1": { "stdout": said },
        "2": { "stdout": "debug_assertions\n" },
    } });
    std::fs::create_dir_all(package.join("target")).expect("a folder");
    let file = package.join("target/.rustc_info.json");
    std::fs::write(file, info.to_string()).expect("a file");
}

/// A standard library of one file for each package, and those that rustc has built from it. `std` asks the packages
/// from crates.io for the feature `small`, and `libc` only for some systems.
pub(super) fn write(library: &Path, libraries: &Path, packages: &[(&str, &str)]) -> StdSource {
    let linked = packages.iter().map(|(name, _)| *name);
    let linked: Vec<_> = linked.filter(|name| LINKED.contains(name)).collect();
    // `core` under another name, for the packages from crates.io
    let other = library.join("rustc-std-workspace-core");
    std::fs::create_dir_all(&other).expect("a folder");
    for (path, text) in [
        (
            library.join("Cargo.toml"),
            "[workspace]\nmembers = []\n[patch.crates-io]\n\
            rustc-std-workspace-core = { path = 'rustc-std-workspace-core' }",
        ),
        (
            library.join("Cargo.lock"),
            "version = 4\n[[package]]\nname = \"libc\"\nversion = \"0.0.0\"\n\
            source = \"registry+https://github.com/rust-lang/crates.io-index\"\n\
            dependencies = [\"rustc-std-workspace-core\"]\n\
            [[package]]\nname = \"rustc-std-workspace-core\"\nversion = \"1.99.0\"",
        ),
        (
            other.join("Cargo.toml"),
            "[package]\nname = \"rustc-std-workspace-core\"\nversion = \"1.99.0\"\nedition = \"2024\"\n\
            [lib]\npath = \"lib.rs\"\n[dependencies]\ncore = { path = \"../core\" }",
        ),
        (other.join("lib.rs"), "#![no_core]\npub use core::*;"),
    ] {
        std::fs::write(path, text).expect("a file");
    }
    for (package, text) in packages {
        let (root, name, used) = match *package {
            name if LINKED.contains(&name) => {
                let used = "[dependencies.rayon]\nversion = \"1\"\noptional = true\n\
                    [dependencies.rustc-std-workspace-core]\nversion = \"1\"";
                (
                    "/cargo/registry/0f",
                    format!("{name}-0.0.1"),
                    used.to_string(),
                )
            }
            "std" => {
                let used = linked.iter().map(|name| {
                    let table = match *name {
                        "libc" => "target.'cfg(unix)'.dependencies",
                        _ => "dependencies",
                    };
                    format!(
                        "[{table}.{name}]\nversion = \"0.0.1\"\ndefault-features = false\nfeatures = [\"small\"]\n"
                    )
                });
                ("/rustc/abc", "library/std".to_string(), used.collect())
            }
            name => ("/rustc/abc", format!("library/{name}"), String::new()),
        };
        let source = match name.strip_prefix("library/") {
            Some(name) => library.join(name),
            None => library.join("vendor").join(&name),
        };
        std::fs::create_dir_all(source.join("src")).expect("a folder");
        std::fs::write(source.join("src/lib.rs"), text).expect("a file");
        let manifest = format!(
            "[package]\nname = \"{package}\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\
            [features]\nsmall = []\n[lints.rust.unexpected_cfgs]\nlevel = \"warn\"\ncheck-cfg = ['cfg(no_rc)']\n{used}"
        );
        std::fs::write(source.join("Cargo.toml"), manifest).expect("a file");
        let name = format!("{name}/src/lib.rs");
        let compiled = entry(root, &name, 0, md5::md5(text.as_bytes()));
        let place = libraries.join(format!("lib{package}-0f.rmeta"));
        std::fs::write(place.with_extension("rlib"), "").expect("a file");
        std::fs::write(place, compiled).expect("a file");
    }
    StdSource {
        folder: library.to_path_buf(),
        libraries: libraries.to_path_buf(),
        compiler: Compiler {
            release: ploke_mbe::STANDARD_RELEASE.to_string(),
            set: "unix\ntarget_os=\"linux\"\n".to_string(),
            declared: "cfg(unix, windows, values(none()))\ncfg(target_os, values(\"linux\"))"
                .to_string(),
        },
    }
}
