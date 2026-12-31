#[macro_export(local_inner_macros)] macro_rules! outer { ($($x:tt)*) => { inner!(); $($x)* } }
#[macro_export] macro_rules! inner { () => { $crate::say() } }
pub fn say() { println!("dep::inner!") }
