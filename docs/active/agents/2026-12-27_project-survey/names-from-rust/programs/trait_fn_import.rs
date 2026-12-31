// edition: 2021
// After tests/ui/use/import_trait_associated_functions.rs, with the released compiler.
trait T { fn go(); }
impl T for u8 { fn go() {} }
use T::go;
fn main() { <u8 as T>::go(); }
