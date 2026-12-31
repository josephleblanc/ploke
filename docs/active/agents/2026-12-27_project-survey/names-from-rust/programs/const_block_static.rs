// `_` for consts and imports gives no name.
const _: () = { trait T { fn hi(&self) { println!("hi") } } impl T for super_::S {} };
mod super_ { pub struct S; }
fn main() { let _ = super_::S; println!("ok") }
