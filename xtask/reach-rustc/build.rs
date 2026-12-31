//! Tells the program where the inside of the compiler lies, so that it starts without `LD_LIBRARY_PATH`.
use std::process::Command;

fn main() {
    let rustc = std::env::var("RUSTC").expect("Cargo sets RUSTC");
    let output = Command::new(rustc)
        .args(["--print", "sysroot"])
        .output()
        .expect("rustc runs");
    let sysroot = String::from_utf8(output.stdout).expect("a path");
    println!("cargo:rustc-link-arg=-Wl,-rpath,{}/lib", sysroot.trim());
    println!("cargo:rerun-if-changed=rust-toolchain.toml");
}
