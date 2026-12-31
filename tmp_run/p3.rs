fn take<T, I>(i: I) -> T where I: Iterator<Item = T> { loop {} }
fn pair<T, P, I>(i: I) -> T where I: Iterator<Item = (T, P)> { loop {} }
pub fn a<T, P, I: IntoIterator<Item = (T, P)>>(i: I) { let a = take(i.into_iter()); }
pub fn b<T, P, I: IntoIterator<Item = (T, P)>>(i: I) { let a = pair(i.into_iter()); }
pub fn c<T, P, I: Iterator<Item = (T, P)>>(i: I) { let a = pair(i); }
pub fn d<T, P, I: IntoIterator<Item = (T, P)>>(i: I) { let a = i.into_iter(); for x in a {} }
pub fn e<I: IntoIterator>(i: I) where I::Item: Iterator<Item = u8> { for x in i { let y = take(x); } }
