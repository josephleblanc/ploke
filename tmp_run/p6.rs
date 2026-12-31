pub fn a(x: Vec<u8>, additional: usize) -> usize {
    let n = Ord::min(x.capacity(), 1usize);
    let m = n - x.len();
    let k = Ord::min(3usize, 1usize);
    let k = Ord::min(x.capacity(), k);
    k
}
pub fn c(n: usize) {
    let (a, b): (Vec<_>, Vec<_>) = (0..n).map(|_| { (1u8, 2u8) }).unzip();
    for (i, (x, y)) in a.into_iter().zip(b).enumerate() { if i == 0 { } }
}
