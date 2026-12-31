pub struct Error;
pub type Result<T> = std::result::Result<T, Error>;
fn seg() -> Result<u8> { Ok(1) }
pub fn a(path: &mut Vec<u8>) -> Result<()> {
    while path.len() > 1 { let value = seg()?; path.push(value); }
    Ok(())
}
pub fn b<K: PartialEq>(x: K, y: K) -> std::result::Result<bool, K> {
    if x == y { return Ok(false); }
    let z = 1;
    Ok(true)
}
pub fn c(x: Option<u8>) -> Option<Result<u8>> {
    match x { None => return Some(Ok(1)), Some(x) => { if x > 1 { return Some(Ok(x)); } } }
    None
}
