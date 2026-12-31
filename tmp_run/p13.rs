pub fn a(b: Option<&Vec<u8>>) { let k = b.map_or(&[][..], |b| &b[..]); }
pub fn b(b: Option<&other::B>) -> &[u8] { b.map_or(&[][..], |b| &**b) }
pub fn c() { let k = &[][..]; let n: &[u8] = k; }
