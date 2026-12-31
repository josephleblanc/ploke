// edition 2015
#[macro_export] macro_rules! go { () => { ::run() } }
#[macro_export] macro_rules! dep { () => { ::old::here() } }
#[macro_export] macro_rules! word { ($i:ident) => { ::$i() } }
pub fn here() { println!("old::here") }
