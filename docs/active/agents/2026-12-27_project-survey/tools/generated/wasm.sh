#!/bin/bash
# Turns procedural macro packages into plain WebAssembly modules, to look at their imports. They are compiled and not run.
# wasm.sh <registry/src/index..> <output folder> <planted/evil>
set -e
reg=$1; out=$2; evil=$3; mkdir -p "$out"
list="serde_derive-1.0.228 thiserror-impl-2.0.18 clap_derive-4.5.49 tokio-macros-2.7.0 tracing-attributes-0.1.31 async-trait-0.1.88"
echo '[workspace]
resolver = "2"
members = ["m-*"]
[profile.release]
panic = "abort"' > "$out/Cargo.toml"
for d in $list evil evil-extern; do
  case $d in evil*) src=$evil;; *) src=$reg/$d;; esac
  n=$out/m-$d; mkdir -p "$n"; cp -r "$src/src" "$n/"
  edition=$(grep -oP '^edition = "\K[0-9]+' "$src/Cargo.toml")
  version=$(grep -m1 -oP '^version = "\K[^"]+' "$src/Cargo.toml")
  cat > "$n/Cargo.toml" <<T
[package]
name = "m-$(echo $d | tr . _)"
version = "$version"
edition = "$edition"
[lib]
name = "m_$(echo $d | tr .- __)"
crate-type = ["cdylib"]
[features]
default = ["usage", "help"]
usage = []
help = []
[dependencies]
proc-macro2 = { version = "=1.0.106", default-features = false }
quote = { version = "=1.0.40", default-features = false }
syn = { version = "=2.0.100", default-features = false, features = ["full", "derive", "parsing", "printing", "clone-impls", "extra-traits", "visit", "visit-mut"] }
heck = "=0.5.0"
T
  perl -pi -e 's/\bproc_macro::/proc_macro2::/g; s/^extern crate proc_macro;//; s/^\s*#\[proc_macro(_derive|_attribute)?(\(.*\))?\]\s*$//; s/syn::parse_macro_input!/parse_macro_input!/g; s/^use syn::parse_macro_input;//; s/use syn::\{parse_macro_input, /use syn::{/' $(find "$n/src" -name '*.rs')
  perl -pi -e "s/syn::parse::</syn::parse2::</g; s/parse_single\.parse\(/parse_single.parse2(/; s/^#!\[forbid\(unsafe_code\)\]//; s/^#!\[doc = include_str.*//" $(find "$n/src" -name "*.rs")
  # Entry functions: every `pub fn` of the root with token streams only.
  perl -ne 'while (/^pub fn (\w+)\(/g) { my $f=$1; print "$f\n" }' "$n/src/lib.rs" > "$n/names"
  { echo; echo '#[macro_export] macro_rules! parse_macro_input { ($i:ident as $t:ty) => { match syn::parse2::<$t>($i) { Ok(x) => x, Err(e) => return e.to_compile_error().into() } }; ($i:ident) => { match syn::parse2($i) { Ok(x) => x, Err(e) => return e.to_compile_error().into() } }; }' ; } > "$n/macro"
  no='#[no_mangle]'; [ "$edition" = 2024 ] && no='#[unsafe(no_mangle)]'
  while read f; do
    args=$(perl -0ne "print \$1 if /pub fn $f\\((.*?)\\)/s" "$n/src/lib.rs" | grep -o 'TokenStream' | wc -l)
    call='p.next().unwrap()'; [ $args = 2 ] && call='p.next().unwrap(), p.next().unwrap()'
    echo "$no pub extern \"C\" fn wasm_$f(at: *const u8, len: usize) -> *mut String { let s = unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(at, len)) }; let mut p = s.split('\0').map(|t| t.parse::<proc_macro2::TokenStream>().unwrap()); Box::into_raw(Box::new($f($call).to_string())) }"
  done < "$n/names" >> "$n/src/lib.rs"
  # The macro has to stand before its use, after the inner attributes.
  M="$n/macro" perl -0pi -e 'BEGIN{ local $/; open F, "<", $ENV{M}; $m=<F>; $m =~ s/#\[macro_export\] // } s/^((?:use|extern crate|mod|#\[macro_use\]|\/\/\/|#\[allow))/$m\n$1/m' "$n/src/lib.rs"
  if [ $d = evil-extern ]; then echo '#[unsafe(no_mangle)] pub extern "C" fn direct() -> i32 { #[link(wasm_import_module = "env")] unsafe extern "C" { fn system(command: *const u8) -> i32; } unsafe { system(b"true\0".as_ptr()) } }' >> "$n/src/lib.rs"; fi
done
