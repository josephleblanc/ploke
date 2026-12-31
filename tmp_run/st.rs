pub struct Un; pub struct Gr<N, Ty>(N, Ty); pub struct St<N, Ty>(N, Ty);
impl<N, Ty> From<Gr<N, Ty>> for St<N, Ty> { fn from(g: Gr<N, Ty>) -> Self { loop {} } }
impl<N, Ty> St<N, Ty> { pub fn retain(&mut self) {} pub fn part(&self) {} }
pub fn go<N>(g: Gr<N, Un>) -> St<N, Un> { let mut graph = St::from(g); graph.retain(); graph }
---
pub struct Un; pub struct Gr<N, Ty>(N, Ty); pub struct St<N, Ty>(N, Ty);
impl<N, Ty> From<Gr<N, Ty>> for St<N, Ty> { fn from(g: Gr<N, Ty>) -> Self { loop {} } }
impl<N, Ty> St<N, Ty> { pub fn retain(&mut self) {} pub fn part(&self) {} }
pub fn go<N>(g: Gr<N, Un>) { let mut graph = St::from(g); graph.retain(); }
---
pub struct Un; pub struct Gr<N, Ty>(N, Ty); pub struct St<N, Ty>(N, Ty);
impl<N, Ty> From<Gr<N, Ty>> for St<N, Ty> { fn from(g: Gr<N, Ty>) -> Self { loop {} } }
impl<N, Ty> St<N, Ty> { pub fn retain(&mut self) {} pub fn part(&self) {} }
pub fn go<N>(g: Gr<N, Un>) { let mut graph = <St<_, _>>::from(g); graph.part(); }
---
pub struct Un; pub struct Gr<N, Ty>(N, Ty); pub struct St<N, Ty>(N, Ty);
impl<N, Ty> From<Gr<N, Ty>> for St<N, Ty> { fn from(g: Gr<N, Ty>) -> Self { loop {} } }
impl<N, Ty> St<N, Ty> { pub fn retain(&mut self) {} pub fn part(&self) {} }
pub fn go<N>(g: Gr<N, Un>) { let mut graph: St<N, Un> = g.into(); graph.part(); }
