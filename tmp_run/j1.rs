fn one(on: bool) { let s = String::new(); let a = if on { &s } else { "lit" }; }
fn two(on: bool) { let s = String::new(); let mut b = Vec::new(); b.push(&s); b.push(&s); }
fn three(on: bool) { let s = String::new(); let a = [("a", &*s), ("b", &s)]; }
fn four(on: bool) { let s = String::new(); let a = &*s; let b = &s; let c = [&s, &s]; }
fn five(on: bool) { let s = String::new(); let a: &str = &s; }
