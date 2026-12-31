pub enum E { A, B(u8) }
pub fn a(e: E) -> [Option<u8>; 2] {
    match e {
        E::A => {
            unreachable!(
                "text {}", 1
            );
        }
        E::B(_) => {
            panic!("text");
        }
    }
}
pub fn b(e: E) -> bool {
    let n = match e { E::A => { if true { return true; } else { return false; } } E::B(n) => n };
    loop { }
    fn inner() {}
}
pub fn c(e: E) -> bool {
    match e { E::A => { return true; } E::B(n) => { return false; } }
}
pub fn d(e: E) -> bool {
    let x: u8 = if true { return true; } else { return false; };
    let y = if true { return true; } else { return false; };
}
