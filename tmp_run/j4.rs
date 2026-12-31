trait Small { fn small(&self) {} }
impl<T> Small for T where f32: From<T> {}
fn take<T: Into<f32>>(x: T) -> T { x }
fn give<T>(x: T) -> T where f32: From<T> { x }
fn keep<T: Into<f64>>(x: T) -> T { x }
fn one() { let a = take(1.0); }
fn two() { let a = give(1.0); }
fn three() { let a = keep(1.0); }
