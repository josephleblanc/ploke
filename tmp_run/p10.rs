use std::collections::{HashMap, BTreeMap};
pub struct Enabled { is_sure: bool, names: Vec<String> }
pub struct Lineage { blocks: Vec<String> }
pub struct B { all: HashMap<(String, u8), Enabled>, lines: BTreeMap<String, Lineage>, other: HashMap<String, Vec<String>> }
impl B {
    fn one(&mut self) { for ((folder, _), enabled) in &mut self.all { enabled.is_sure &= !false; } }
    fn two(&mut self) { for lineage in self.lines.values_mut() { lineage.blocks.sort(); } }
    fn three(&mut self) { for (id, blocks) in &mut self.other { blocks.sort_by_key(|own| 1u8); *blocks = Vec::new(); } }
    fn four(&mut self) { for (id, blocks) in &self.other { let a = blocks.len(); } }
}
---
const SHIFTS: [[u32; 4]; 4] = [[0; 4]; 4];
fn word(at: usize) -> u32 { 1 }
pub fn add(state: &[u32; 4]) {
    let (mut a, mut b, mut c, mut d) = *state;
    for step in 0..64 {
        let (mixed, at) = match step / 16 { 0 => (b & c, step), 1 => (d & b, 5 * step + 1), _ => (c ^ b, 7 * step) };
        let sum = a.wrapping_add(mixed).wrapping_add(word(at % 16));
        let turned = sum.rotate_left(SHIFTS[step / 16][step % 4]);
        (a, d, c, b) = (d, c, b, turned);
    }
}
pub fn bound(on: bool) { for attempt in 0..2 { if attempt == 0 && on { continue; } } }
pub async fn wait() -> u8 { 1 }
pub async fn stop() { for attempt in 0..2 { let x = wait().await; if attempt == 0 { continue; } return; } }
