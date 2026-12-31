pub trait IndexType: Copy {} impl IndexType for u32 {}
#[derive(Clone, Copy)] pub struct NodeIndex<Ix>(Ix);
impl<Ix: IndexType> NodeIndex<Ix> { pub fn new(x: usize) -> Self { loop {} } }
pub struct Graph<N, Ix> { n: Vec<N>, i: Ix }
impl<N, Ix: IndexType> Graph<N, Ix> {
  pub fn with(a: usize) -> Self { loop {} }
  pub fn add(&mut self, n: N) -> NodeIndex<Ix> { loop {} }
  pub fn check(&self) {}
}
pub fn go<'a, N, Ix: IndexType, F, N2>(g: &'a Graph<N, Ix>, w: &'a N, mut f: F) -> Graph<N2, Ix> where F: FnMut(NodeIndex<Ix>, &'a N) -> Option<N2> {
  let mut r = Graph::with(3);
  if let Some(x) = f(NodeIndex::new(1), w) { r.add(x); }
  r.check();
  r
}
