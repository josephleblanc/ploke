#[macro_export] macro_rules! go { () => { $crate::here() } } pub fn here() { println!("dep::go!") }
