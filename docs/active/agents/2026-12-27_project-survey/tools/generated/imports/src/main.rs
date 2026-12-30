//! What a WebAssembly module can ask of the world: its import section, read directly. No imports, no way out.
fn num(b: &[u8], i: &mut usize) -> usize { let (mut n, mut s) = (0, 0); loop { let x = b[*i]; *i += 1; n |= ((x & 127) as usize) << s; s += 7; if x < 128 { return n } } }
fn main() {
    for f in std::env::args().skip(1) {
        let b = std::fs::read(&f).unwrap();
        assert_eq!(&b[..8], b"\0asm\x01\0\0\0");
        let (mut i, mut found, mut start, mut exports) = (8, vec![], false, 0);
        while i < b.len() {
            let id = b[i]; i += 1;
            let end = { let n = num(&b, &mut i); i + n };
            let mut j = i;
            if id == 2 { for _ in 0..num(&b, &mut j) {
                let mut text = |j: &mut usize| { let n = num(&b, j); let s = String::from_utf8(b[*j..*j + n].to_vec()).unwrap(); *j += n; s };
                let (m, n) = (text(&mut j), text(&mut j));
                found.push(format!("{m}.{n}"));
                let kind = b[j]; j += 1;
                match kind { 0 => { num(&b, &mut j); } k => { found.push(format!("(kind {k}, rest not read)")); break } }
            } }
            if id == 7 { exports = num(&b, &mut j) }
            start |= id == 8;
            i = end;
        }
        println!("{}: {} KB, imports {}: {:?}, start function: {start}, exports {exports}", f.rsplit('/').next().unwrap(), b.len() / 1024, found.len(), found);
    }
}
