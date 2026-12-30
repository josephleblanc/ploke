//! `${..}` that rustc refuses. `rejected_unstable.txt` holds its errors, as in `rejected.rs`.
#![feature(macro_metavar_expr, macro_metavar_expr_concat)]
#![crate_type = "lib"]
#![allow(unused)]

macro_rules! sink { ($($t:tt)*) => {}; }

macro_rules! count_depth { ($($($a:ident)*;)*) => { sink! { ${count($a, 1)} } }; }
count_depth! {}
count_depth! { a; }

macro_rules! count_one { ($a:ident) => { sink! { ${count($a)} } }; }
count_one! { a }

macro_rules! count_unknown { () => { sink! { ${count($a)} } }; }
count_unknown! {}

macro_rules! index_outside { ($($a:ident)*) => { sink! { ${index()} } }; }
index_outside! { a }

macro_rules! len_depth { ($($a:ident)*) => { sink! { $($a ${len(1)})* } }; }
len_depth! {}
len_depth! { a }

macro_rules! ignore_unknown { () => { sink! { ${ignore($a)} } }; }
ignore_unknown! {}

macro_rules! concat_fragment { ($a:expr) => { sink! { ${concat(x, $a)} } }; }
concat_fragment! { a }

macro_rules! concat_no_name { ($a:tt) => { sink! { ${concat($a, x)} } }; }
concat_no_name! { 1 }
concat_no_name! { a }
concat_no_name! { r#fn }
concat_no_name! { 1u8 }
concat_no_name! { + }
concat_no_name! { "a-" }

macro_rules! concat_unknown { () => { sink! { ${concat($a, x)} } }; }
concat_unknown! {}

macro_rules! concat_repeats { ($($a:ident)*) => { sink! { ${concat($a, x)} } }; }
concat_repeats! { a }

macro_rules! concat_number { ($($a:ident)*) => { sink! { ${concat(1, x)} } }; }
macro_rules! concat_raw { ($($a:ident)*) => { sink! { ${concat(r#a, x)} } }; }
macro_rules! concat_one { ($($a:ident)*) => { sink! { ${concat(x)} } }; }
macro_rules! no_dollar { ($($a:ident)*) => { sink! { ${count(a)} } }; }
macro_rules! no_function { ($($a:ident)*) => { sink! { ${size($a)} } }; }
macro_rules! dollar_in_pattern { ($$ a) => { sink! {} }; }
