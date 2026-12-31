pub struct TypeAttr { pub expr: Expr }
pub enum Expr { Break(Box<Expr>), Other(u8) }
pub trait FuncLR<L, R> { type T; }
impl<L, R, T, F: FnMut(L, R) -> T> FuncLR<L, R> for F { type T = T; }
pub struct MergeFuncLR<F, T>(F, std::marker::PhantomData<T>);
pub struct MergeBy<I, J, F> { left: I, right: J, cmp_fn: F }
pub type MergeJoinBy<I, J, F> = MergeBy<I, J, MergeFuncLR<F, <F as FuncLR<<I as Iterator>::Item, <J as Iterator>::Item>>::T>>;
pub fn merge_join_by<I, J, F, T>(left: I, right: J, cmp_fn: F) -> MergeJoinBy<I::IntoIter, J::IntoIter, F>
where I: IntoIterator, J: IntoIterator, F: FnMut(I::Item, J::Item) -> T,
{
    MergeBy { left: left.into_iter(), right: right.into_iter(), cmp_fn: MergeFuncLR(cmp_fn, std::marker::PhantomData) }
}
---
pub struct Pun<T, P>(Vec<(T, P)>);
pub enum Pair<T, P> { A(T, P), B(T) }
fn do_extend<T, P, I>(p: &mut Pun<T, P>, i: I) where I: Iterator<Item = Pair<T, P>> {}
impl<T, P> Pun<T, P> { fn new() -> Self { Pun(Vec::new()) } }
pub fn go<T, P, I: IntoIterator<Item = Pair<T, P>>>(i: I) -> Pun<T, P> {
    let mut ret = Pun::new();
    do_extend(&mut ret, i.into_iter());
    ret
}
---
pub fn go(names: Vec<String>, flag: Option<u8>, f: &mut std::fmt::Formatter) -> std::fmt::Result {
    for (i, name) in names.iter().enumerate() {
        if i > 0 || flag.is_some() {
            f.write_str("::")?;
        }
    }
    let mut n = 0;
    for i in 1..=n {
        names[i - 1].len();
        names[n].len();
        n += 1;
    }
    let x = !0 as *mut u8;
    Ok(())
}
