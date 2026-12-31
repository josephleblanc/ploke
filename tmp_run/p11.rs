const SHIFTS: [[u32; 4]; 4] = [[0; 4]; 4];
fn word(at: usize) -> u32 { 1 }
pub fn add(state: &mut [u32; 4]) {
    let [mut a, mut b, mut c, mut d] = *state;
    for step in 0..64 {
        let (mixed, at) = match step / 16 { 0 => (b & c, step), 1 => (d & b, 5 * step + 1), _ => (c ^ b, 7 * step) };
        let sum = a.wrapping_add(mixed).wrapping_add(word(at % 16));
        let turned = sum.rotate_left(SHIFTS[step / 16][step % 4]);
        (a, d, c, b) = (d, c, b, turned);
    }
}
---
pub fn bound(on: bool) { for attempt in 0..2 { if attempt == 0 { continue; } } }
pub fn bound2(on: bool) { for attempt in 0..2 { if attempt == 0 { } } }
pub fn bound3(on: bool) { for attempt in 0..2 { if attempt == 0 && on { } let a = attempt == 1; } }
