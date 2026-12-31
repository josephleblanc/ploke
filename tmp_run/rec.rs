fn record() -> syn_parser::resolve::impls::StdRecord {
    use syn_parser::parser::std_source::{Compiler, StdSource, StdVersion};
    let rustc = std::path::Path::new("rustc");
    let version = StdVersion::ask(rustc, None).unwrap();
    let root = std::process::Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    let root = std::path::PathBuf::from(String::from_utf8_lossy(&root.stdout).trim());
    let source = StdSource {
        folder: root.join("lib/rustlib/src/rust/library"),
        libraries: root.join("lib/rustlib").join(&version.target).join("lib"),
        compiler: Compiler::ask(rustc, &version).unwrap(),
    };
    syn_parser::resolve::impls::StdRecord::make(
        std::path::Path::new("target/count-calls"),
        &version,
        &source,
    )
    .unwrap()
}
