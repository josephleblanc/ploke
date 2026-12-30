//! `${..}` and `$$`, which only the nightly rustc allows. `unstable.txt` holds what it makes of them, as in
//! `accepted.rs`.
#![feature(macro_metavar_expr, macro_metavar_expr_concat, macro_guard_matcher, macro_attr, macro_derive)]
#![allow(unused)]
#![crate_type = "lib"]

macro_rules! sink { ($($t:tt)*) => {}; }
macro_rules! trees { ($($t:tt)*) => { sink! { $(<$t>)* } }; }

macro_rules! count_all {
    ($($a:ident: $($b:ident)*;)*) => {
        sink! {
            [${count($a)} ${count($b)} ${count($b, 0)} ${count($b, 1)}]
            $([${count($b)} ${count($b, 0)}])*
        }
    };
}
count_all! { x: a b; y: ; z: c d e; }

macro_rules! numbers {
    ($($a:ident: $($b:ident)*;)*) => {
        sink! { $([${index()} ${index(0)} ${len()} $a] $($b ${index()} ${index(1)} ${len()} ${len(1)})*)* }
    };
}
numbers! { x: a b; y: ; z: c; }

macro_rules! ignored { ($($a:ident)*; $b:ident) => { sink! { $(1 ${ignore($a)} +)* 0 ${ignore($b)} } }; }
ignored! { a b c; d }

macro_rules! joined_two {
    ($a:ident $($b:ident)*; $c:literal $d:tt) => {
        sink! { ${concat($a, _x, $a)} $(${concat(get_, $b, "_mut")})* ${concat(a, $c)} ${concat($d, $a)} }
    };
}
joined_two! { one two three; 4 five }
joined_two! { one; "text" six }

macro_rules! define_two {
    ($name:ident) => {
        macro_rules! $name { ($$($y:ident),*) => { trees! { $$($y;)* } }; }
    };
}
define_two! { made }
made! { a, b }

macro_rules! guards { ($p:pat $g:guard => $e:expr) => { trees! { $p $g $e } }; }
guards! { Some(x) if x > 1 && let Some(y) = x => y }

macro_rules! with_attributes {
    (a) => { sink! { call } };
    attr($($x:tt)*) ($($i:tt)*) => { trees! { $($x)* / $($i)* } };
    derive() ($(#[$m:meta])* struct $x:ident;) => { sink! { derive $x } };
}
with_attributes! { a }
