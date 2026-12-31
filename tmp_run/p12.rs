use std::collections::HashMap;
pub fn a(m: &mut HashMap<String, u8>) { for x in m { let y = x; } }
pub fn b(m: &HashMap<String, u8>) { for x in m { let y = x; } }
pub fn c(m: &mut HashMap<String, u8>) { let i = m.into_iter(); }
pub struct E { on: bool }
pub fn d(m: &mut HashMap<String, E>) { for ((x, z)) in m { let y = x; let k = z.on; } }
---
pub struct P { id: u8, v: std::process::ExitStatusError2 }
pub struct Q { all: Vec<P> }
impl Q { pub fn a(&self) { let x = self.all.iter().next(); for y in &self.all { let z = y.id; } } }
pub fn b(b: Option<&Vec<u8>>) { let k = b.map_or(&[][..], |b| &**b); let n = k.len(); }
pub fn c<const N: usize>(all: [usize; N], left: &[u8]) { for i in 0..N { let q = all[i]; } for i in 0..left.len() { let q = left[i]; } }
