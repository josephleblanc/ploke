//! Wraps the entry functions of procedural macro packages, so that a normal `cargo build` writes down what goes in and comes out.
//! `instrument [--standin] <original folder> <folder of the copy> <package-dir>...` writes the changed root file into the copy.
use std::{fs, path::Path};

/// Comments, strings and chars blanked with spaces, same length.
fn mask(src: &str) -> Vec<u8> {
    let b = src.as_bytes();
    let mut m = b.to_vec();
    let mut i = 0;
    let blank = |m: &mut Vec<u8>, from: usize, to: usize| for x in &mut m[from..to] { if *x != b'\n' { *x = b' ' } };
    while i < b.len() {
        let start = i;
        if b[i..].starts_with(b"//") { while i < b.len() && b[i] != b'\n' { i += 1 } blank(&mut m, start, i); }
        else if b[i..].starts_with(b"/*") {
            let mut d = 0;
            loop { if b[i..].starts_with(b"/*") { d += 1; i += 2 } else if b[i..].starts_with(b"*/") { d -= 1; i += 2; if d == 0 { break } } else { i += 1 } }
            blank(&mut m, start, i);
        }
        else if b[i] == b'r' && (b[i + 1] == b'"' || (b[i + 1] == b'#' && (b[i + 2] == b'"' || b[i + 2] == b'#'))) && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_') || b[i - 1] == b'b') {
            let mut h = 0; i += 1; while b[i] == b'#' { h += 1; i += 1 } i += 1;
            let end = format!("\"{}", "#".repeat(h));
            i += src[i..].find(&end).unwrap() + end.len();
            blank(&mut m, start, i);
        }
        else if b[i] == b'"' { i += 1; while b[i] != b'"' { if b[i] == b'\\' { i += 1 } i += 1 } i += 1; blank(&mut m, start, i); }
        else if b[i] == b'\'' && (b[i + 1] == b'\\' || src[i + 1..].chars().next().is_some_and(|c| b.get(i + 1 + c.len_utf8()) == Some(&b'\''))) {
            i += 1; if b[i] == b'\\' { i += 2 } while b[i] != b'\'' { i += 1 } i += 1; blank(&mut m, start, i);
        }
        else { i += 1 }
    }
    m
}
fn close(m: &[u8], open: usize) -> usize {
    let (mut d, mut i) = (0i32, open);
    loop { match m[i] { b'(' | b'{' | b'[' => d += 1, b')' | b'}' | b']' => { d -= 1; if d == 0 { return i } } _ => {} } i += 1 }
}

/// `--script-record` / `--script-standin`: the same for build scripts.
fn scripts(mode: &str, from: &str, root: &str, dirs: impl Iterator<Item = String>) {
    let mut n = 0;
    for dir in dirs {
        let (from, to) = (Path::new(from).join(&dir), Path::new(root).join(&dir));
        let toml = fs::read_to_string(to.join("Cargo.toml")).unwrap();
        let file = toml.lines().find_map(|l| l.strip_prefix("build = \"")).map(|p| p.trim_end_matches('"')).unwrap_or("build.rs");
        let src = fs::read_to_string(from.join(file)).unwrap();
        let shared = include_str!("script.rs");
        let out = if mode == "--script-standin" { format!("fn main() {{ __gen_script::answer() }}\n{shared}") } else {
            let m = String::from_utf8_lossy(&mask(&src)).into_owned();
            let (mut out, mut at) = (String::new(), 0);
            while let Some(p) = m[at..].find("fn main(") { out.push_str(&src[at..at + p]); out.push_str("fn __gen_main("); at += p + 8; }
            out.push_str(&src[at..]);
            format!("{out}\nfn main() -> impl std::process::Termination {{ __gen_script::remember(); __gen_main() }}\n{shared}")
        };
        let new = to.join(file).with_extension("new");
        fs::write(&new, out).unwrap();
        fs::rename(&new, to.join(file)).unwrap();
        n += 1;
    }
    println!("{n} build scripts");
}

fn main() {
    if std::env::args().nth(1).is_some_and(|a| a.starts_with("--script")) {
        let mut a = std::env::args().skip(1);
        let (mode, from, root) = (a.next().unwrap(), a.next().unwrap(), a.next().unwrap());
        return scripts(&mode, &from, &root, a);
    }
    let mut args = std::env::args().skip(1).peekable();
    let standin = args.next_if(|a| a == "--standin").is_some();
    let from = args.next().unwrap();
    let root = args.next().unwrap();
    let literal_in = include_str!("standin.rs").replace("// LITERAL", include_str!("literal.rs"));
    let (mut packages, mut entries) = (0, 0);
    for dir in args {
        let (from, dir) = (Path::new(&from).join(&dir), Path::new(&root).join(&dir));
        let toml = fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        let lib = toml.split("[lib]").nth(1).and_then(|t| t.split("\n[").next()).and_then(|t| t.lines().find_map(|l| l.strip_prefix("path = "))).map(|p| p.trim_matches('"').to_string()).unwrap_or("src/lib.rs".into());
        let file = dir.join(lib);
        let src = fs::read_to_string(from.join(file.strip_prefix(&dir).unwrap())).unwrap();
        let m = mask(&src);
        let ms = String::from_utf8_lossy(&m).into_owned();
        let pkg = dir.file_name().unwrap().to_str().unwrap().to_string();
        let mut out = String::new();
        let (mut done, mut at, mut n) = (0, 0, 0);
        while let Some(p) = ms[at..].find("#[proc_macro") {
            let a = at + p;
            let f = a + ms[a..].find("fn ").unwrap();
            let open = f + ms[f..].find('(').unwrap();
            let name = src[f + 3..open].trim();
            let end = close(&m, open);
            let brace = end + ms[end..].find('{').unwrap();
            let last = close(&m, brace);
            let ret = src[end + 1..brace].trim();
            // Arguments: `pattern: Type`, split at commas of the top level.
            let list: Vec<(String, String)> = src[open + 1..end].split(',').filter(|x| !x.trim().is_empty()).map(|x| { let (p, t) = x.split_once(':').unwrap(); (p.trim().into(), t.trim().into()) }).collect();
            let ty = &list[0].1;
            let head = &src[done..open + 1];
            out.push_str(&if standin { head.replace("#[proc_macro_error]", "") } else { head.to_string() });
            out.push_str(&list.iter().enumerate().map(|(i, (_, t))| format!("__g{i}: {t}")).collect::<Vec<_>>().join(", "));
            if standin {
                out.push_str(&format!(") {ret} {{ crate::__gen_record::answer({pkg:?}, stringify!({name}), &[{}]) }}", (0..list.len()).map(|i| format!("__g{i}")).collect::<Vec<_>>().join(", ")));
                done = last + 1; at = done; n += 1;
                continue;
            }
            out.push_str(&format!(") {ret} {{ let __in = [{}]; {} crate::__gen_record::rec({pkg:?}, stringify!({name}), &__in, move || -> {ty} ",
                (0..list.len()).map(|i| format!("__g{i}.clone()")).collect::<Vec<_>>().join(", "),
                list.iter().enumerate().map(|(i, (p, _))| format!("let {p} = __g{i};")).collect::<String>()));
            out.push_str(&src[brace..last + 1]);
            out.push_str(&format!(", &|a| {name}({})) }}", (0..list.len()).map(|i| format!("a[{i}].clone()")).collect::<Vec<_>>().join(", ")));
            done = last + 1;
            at = done;
            n += 1;
        }
        out.push_str(&src[done..]);
        let own_tokens = toml.contains("[dependencies.proc-macro2]") || toml.lines().any(|l| l.starts_with("proc-macro2"));
        let recorder = include_str!("record.rs").replace("FORCE_ON;", if own_tokens { "proc_macro2::fallback::force();" } else { "" }).replace("FORCE_OFF;", if own_tokens { "proc_macro2::fallback::unforce();" } else { "return result;" });
        out.push('\n');
        out.push_str(if standin { literal_in.as_str() } else { recorder.as_str() });
        let new = file.with_extension("new"); // the old one may be a hard link to the real registry
        fs::write(&new, out).unwrap();
        fs::rename(&new, &file).unwrap();
        println!("{pkg}: {n} entry functions");
        packages += 1; entries += n;
    }
    println!("{packages} packages, {entries} entry functions");
}
