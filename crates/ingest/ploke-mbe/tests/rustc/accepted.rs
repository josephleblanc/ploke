//! Calls that rustc accepts. `accepted.txt` holds what it makes of them, and `../expansions.rs` compares.
//! `make.sh` has saved it.
#![allow(unused)]
#![crate_type = "lib"]

/// Ends every chain, so that any tokens can stand in an output.
macro_rules! sink { ($($t:tt)*) => {}; }

/// Shows each token tree in `<>`. An invisible group is one tree, so this shows where they are.
macro_rules! trees { ($($t:tt)*) => { sink! { $(<$t>)* } }; }

// ---- Rules and tokens ----

macro_rules! empty { () => { sink! { nothing } }; }
empty! {}
empty!();
empty![];

macro_rules! first_wins {
    (a) => { sink! { one } };
    ($x:ident) => { sink! { two $x } };
    ($($x:tt)*) => { sink! { three $($x)* } };
}
first_wins! { a }
first_wins! { b }
first_wins! { r#a }
first_wins! { a b }
first_wins! { 'a }

macro_rules! operators {
    (=>) => { sink! { arrow } };
    (= >) => { sink! { two tokens } };
    (>>=) => { sink! { shift } };
    (> >=) => { sink! { other } };
    ($a:tt $b:tt) => { sink! { $a and $b } };
    ($a:tt) => { sink! { one $a } };
}
operators! { => }
operators! { = > }
operators! { =
    > }
operators! { >>= }
operators! { > >= }
operators! { && }
operators! { & & }
operators! { ..= }
operators! { .. = }
operators! { -> }
operators! { - > }
operators! { +=+ }
operators! { ::: }

macro_rules! delimiters {
    ((a)) => { sink! { round } };
    ([a]) => { sink! { square } };
    ({a}) => { sink! { curly } };
    ({$($x:tt)*} [] ($y:tt)) => { sink! { [$($x)*] $y } };
}
delimiters! { (a) }
delimiters! { [a] }
delimiters! { {a} }
delimiters! { {a (b c) d} [] ([e]) }

macro_rules! literals {
    (1) => { sink! { one } };
    (0x1) => { sink! { hex } };
    ("a") => { sink! { text } };
    (r"a") => { sink! { raw } };
    ('a') => { sink! { character } };
    ('a) => { sink! { lifetime } };
    ($x:tt) => { sink! { other $x } };
}
literals! { 1 }
literals! { 0x1 }
literals! { 1u8 }
literals! { "a" }
literals! { r"a" }
literals! { r#"a"# }
literals! { b"a" }
literals! { 'a' }
literals! { 'a }

// A doc comment in a call is an attribute. One in a pattern is no token at all.
macro_rules! comments {
    (
        /// Not a part of the pattern.
        $(#[$m:meta])* $x:ident) => { sink! { $(<$m>)* $x } };
}
comments! { /// Text
    a }
comments! { #[doc = "Text"] b }
comments! { /** One */ #[inline] /// Two
    c }

macro_rules! dollars { ($a:tt $b:tt) => { sink! { $b $a } }; }
dollars! { $ x }

// ---- Repetitions ----

macro_rules! counts {
    (star $($x:ident)*) => { sink! { $($x)* } };
    (plus $($x:ident)+) => { sink! { $($x)+ } };
    (maybe $($x:ident)?) => { sink! { [$($x)?] } };
    (commas $($x:ident),*) => { sink! { $($x),* } };
    (trailing $($x:ident),* $(,)?) => { sink! { $($x;)* } };
    (arrows $($x:ident)=>+) => { sink! { $($x)=>* } };
    (colons $($x:ident)::*) => { sink! { $($x)::* } };
    (plusses $($x:ident)+*) => { sink! { $($x)+* } };
    (stars $($x:ident)*+) => { sink! { $($x)*+ } };
    (words $($x:ident)and+) => { sink! { $($x)or* } };
    (after $($x:ident)* ; $y:ident) => { sink! { $y $($x)* } };
}
counts! { star }
counts! { star a b c }
counts! { plus a }
counts! { plus a b }
counts! { maybe }
counts! { maybe a }
counts! { commas }
counts! { commas a, b }
counts! { trailing a, b, }
counts! { trailing a }
counts! { trailing , }
counts! { arrows a => b => c }
counts! { colons a::b }
counts! { plusses a b * }
counts! { stars + }
counts! { words a and b }
counts! { after a b; c }
counts! { after ; c }

macro_rules! nested {
    ($($name:ident { $($field:ident: $($word:ident)+),* })*) => {
        sink! { $([$name $($field = ($($word)-+);)*])* }
    };
}
nested! { a { x: one two, y: three } b {} c { z: four } }

macro_rules! lockstep {
    ($($a:ident)*; $($b:ident)*; $c:ident) => { sink! { $($a $b $c)* } };
}
lockstep! { a b; c d; e }
lockstep! { ; ; e }

// The outer name is the same in each repetition of the inner one.
macro_rules! outer_in_inner {
    ($($a:ident: $($b:ident)*;)*) => { sink! { $($($a::$b),*;)* } };
}
outer_in_inner! { a: b c; d: ; e: f; }

// `$b` repeats once outside, and is used at the depth of `$a` and one deeper.
macro_rules! two_lists {
    ($($b:ident)*; $($a:ident)*) => { sink! { $($a $b)* / $($b)* / $($a)* } };
}
two_lists! { a b; c d }

macro_rules! repeats_without_names { ($(a)* $(b c),*) => { sink! { done } }; }
repeats_without_names! { a a b c, b c }
repeats_without_names! {}

macro_rules! ends {
    ($(a)* b) => { sink! { b } };
    ($(a),+ ; c) => { sink! { c } };
}
ends! { a a b }
ends! { a, a; c }

// ---- Fragments ----

macro_rules! exprs { ($($e:expr),*) => { trees! { $($e)* } }; }
exprs! { 1 + 2, a, -b, f(x)[0]?.await, S { a: 1 }, |x| x + 1, if a { b } else { c }, #[cold] d }
exprs! { &&a, ..b, ..=c, <T as U>::V, 'a: loop {}, ::std::x, (1), [1; 2], { 1 }, crate::a, self, return }
exprs! { 1, "a", true, a!(b), unsafe { x }, async {}, move || {}, (a as u8) < b, x..y, *p = 3 }

macro_rules! or_token {
    ($e:expr) => { sink! { expr } };
    ($($t:tt)*) => { sink! { tokens } };
}
or_token! { a + b }
or_token! { => }
or_token! { += 1 }
or_token! { + 1 }
or_token! { where }
or_token! { struct }
or_token! { }
or_token! { _ }
or_token! { const { 1 } }
or_token! { let }
or_token! { -> u8 }
or_token! { ; }

macro_rules! or_2021 {
    ($e:expr_2021) => { sink! { expr } };
    ($($t:tt)*) => { sink! { tokens } };
}
or_2021! { a + b }
or_2021! { _ }
or_2021! { const { 1 } }

macro_rules! types { ($($t:ty),*) => { trees! { $($t)* } }; }
types! { u8, &'a mut T, Vec<Vec<u8>>, (A, B), [u8; 3], fn(A) -> B, impl A + 'static, dyn B, !, _, *const u8, <A as B>::C, m!(x) }
types! { for<'a> fn(&'a u8), ::a::b, Fn(A) -> B, unsafe extern "C" fn(u8, ...) }

macro_rules! type_then { ($t:ty > $($r:tt)*) => { sink! { [$t] $($r)* } }; }
type_then! { Vec<u8>> x }

macro_rules! or_type {
    ($t:ty) => { sink! { type } };
    ($($t:tt)*) => { sink! { tokens } };
}
or_type! { a::B<C> }
or_type! { 1 }
or_type! { enum }
or_type! { + A }
or_type! { ?Sized }

macro_rules! patterns { ($($p:pat),*) => { trees! { $($p)* } }; }
patterns! { a, A | B, | C | D, Some(x), S { a, .. }, 1..=2, ref mut x, &y, [a, ..], _, -1, x @ 3, a::B, (a | b), .. }
macro_rules! pattern_params { ($($p:pat_param)|*) => { trees! { $($p)* } }; }
pattern_params! { a | Some(b) | c @ (1 | 2) }

macro_rules! statements { ($($s:stmt;)*) => { trees! { $($s)* } }; }
statements! { let a = 1; let b: u8; a.b(); x = 3; m!(a); return 1; let Some(x) = y else { return }; #[cold] let c = 2; }

macro_rules! one_statement {
    ($s:stmt) => { trees! { $s } };
    ($s:stmt; $($t:tt)*) => { trees! { $s rest $($t)* } };
}
one_statement! { fn f() {} }
one_statement! { struct S; }
one_statement! { use a::b; }
one_statement! { m! { a } }
one_statement! { if a {} else {} }
one_statement! { { 1 } }
one_statement! { macro_rules! x { () => {} } }

macro_rules! blocks { ($($b:block)*) => { trees! { $($b)* } }; }
blocks! { {} { a; b } { let x = 1; x } }

macro_rules! items { ($($i:item)*) => { trees! { $($i)* } }; }
items! {
    /// Text
    #[inline] pub fn f<T>(a: T) -> u8 where T: Copy { 1 }
    struct A; struct B(u8); enum C { D } pub(crate) mod e; mod f { use g; }
    impl<T> A for B {} const _: () = (); static mut X: u8 = 1; type Y = Z;
    unsafe extern "C" { fn h(); } trait I { fn j(); } m!(a); m! { b } macro_rules! k { () => {} }
    pub use a::{b, c as d}; extern crate alloc; union U { a: u8 }
}

macro_rules! metas { ($(#[$m:meta])*) => { trees! { $($m)* } }; }
metas! { #[inline] #[doc = "a"] #[cfg(any(a, b = "c"))] #[a::b { c }] #[unsafe(no_mangle)] #[doc = concat!("a", "b")] }

macro_rules! paths { ($($p:path),*) => { trees! { $($p)* } }; }
paths! { a, a::b, ::a::b, Vec<u8>, Vec::<u8>, crate::a, self::b, super::c, Self::D, Fn(A) -> B, a::b<C>::D }

macro_rules! idents { ($($i:ident)*) => { trees! { $($i)* } }; }
idents! { a r#fn fn self Self crate union true _a macro_rules }
macro_rules! or_ident {
    ($i:ident) => { sink! { ident } };
    ($t:tt) => { sink! { token } };
}
or_ident! { _ }
or_ident! { 'a }
or_ident! { 1 }

macro_rules! lifetimes { ($($l:lifetime),*) => { trees! { $($l)* } }; }
lifetimes! { 'a, 'static, '_, 'r#b }

macro_rules! some_literals { ($($l:literal)*) => { trees! { $($l)* } }; }
some_literals! { 1 -1 - 2.0 "a" b"b" 'c' true false r#"d"# 1u8 c"e" 1e3 }

macro_rules! or_literal {
    ($l:literal) => { sink! { literal } };
    ($($t:tt)*) => { sink! { tokens } };
}
or_literal! { a }
or_literal! { r#true }
or_literal! { (1) }
or_literal! { + 1 }

macro_rules! visibilities { ($($v:vis fn $x:ident;)*) => { trees! { $($v $x)* } }; }
visibilities! { fn a; pub fn b; pub(crate) fn c; pub(super) fn d; pub(self) fn e; pub(in a::b) fn f; }

macro_rules! fields { ($($v:vis $t:ty),*) => { trees! { $([$v] [$t])* } }; }
fields! { u8, pub u8, pub (u8), pub (crate) u8, pub (a, b), pub (crate, b), pub(in x) (u8) }

macro_rules! empty_vis {
    ($v:vis) => { sink! { vis } };
    () => { sink! { none } };
}
empty_vis! {}
empty_vis! { pub }
empty_vis! { pub(crate) }

macro_rules! any_tree { ($($t:tt)*) => { trees! { $($t)* } }; }
any_tree! { a => (b c) [d] {e} >>= 'a 1 -1 $x ... }

// ---- Fragments handed to another macro ----

macro_rules! what {
    ($i:ident) => { sink! { ident } };
    ($l:lifetime) => { sink! { lifetime } };
    ($l:literal) => { sink! { literal } };
    (a) => { sink! { never } };
    ($t:ty) => { sink! { type } };
    ($e:expr) => { sink! { expr } };
    ($v:vis) => { sink! { vis } };
    ($t:tt) => { sink! { tree } };
    ($($t:tt)*) => { sink! { trees } };
}
macro_rules! hand_on {
    (expr $x:expr) => { what! { $x } };
    (ty $x:ty) => { what! { $x } };
    (pat $x:pat) => { what! { $x } };
    (path $x:path) => { what! { $x } };
    (ident $x:ident) => { what! { $x } };
    (tt $x:tt) => { what! { $x } };
    (lifetime $x:lifetime) => { what! { $x } };
    (literal $x:literal) => { what! { $x } };
    (block $x:block) => { what! { $x } };
    (item $x:item) => { what! { $x } };
    (stmt $x:stmt) => { what! { $x } };
    (meta $x:meta) => { what! { $x } };
    (vis $x:vis,) => { what! { $x } };
}
hand_on! { expr a }
hand_on! { expr 1 }
hand_on! { expr -1 }
hand_on! { expr 1 + 1 }
hand_on! { ty a }
hand_on! { pat a }
hand_on! { path a }
hand_on! { ident a }
hand_on! { tt a }
hand_on! { tt (a) }
hand_on! { lifetime 'a }
hand_on! { literal 1 }
hand_on! { literal -1 }
hand_on! { block { a } }
hand_on! { item struct A; }
hand_on! { stmt let a = 1 }
hand_on! { meta a }
hand_on! { vis pub, }
hand_on! { vis , }

macro_rules! token_a {
    (a) => { sink! { the token } };
    ($($t:tt)*) => { sink! { something else } };
}
macro_rules! to_token_a {
    (ident $x:ident) => { token_a! { $x } };
    (tt $x:tt) => { token_a! { $x } };
    (expr $x:expr) => { token_a! { $x } };
}
to_token_a! { ident a }
to_token_a! { tt a }
to_token_a! { expr a }

// A fragment of the same kind is not wrapped twice. One of another kind is.
macro_rules! twice {
    (expr $x:expr) => { twice! { again $x } };
    (again $x:expr) => { trees! { $x } };
    (literal $x:literal) => { twice! { as_expr $x } };
    (as_expr $x:expr) => { twice! { as_literal $x } };
    (as_literal $x:literal) => { trees! { $x } };
    (item $($x:item)*) => { twice! { items $($x)* } };
    (items $($x:item)*) => { trees! { $($x)* } };
    (product $x:expr) => { exprs! { $x * 2, 2 * $x } };
}
twice! { expr 1 + 2 }
twice! { literal 3 }
twice! { item fn a() {} struct B; }
twice! { product 1 + 2 }

// ---- Macros that call and define macros ----

macro_rules! munch {
    ([$($done:tt)*]) => { sink! { $($done)* } };
    ([$($done:tt)*] $a:ident => $b:expr; $($rest:tt)*) => { munch! { [$($done)* ($b, $a)] $($rest)* } };
    ([$($done:tt)*] $a:tt $($rest:tt)*) => { munch! { [$a $($done)*] $($rest)* } };
}
munch! { [] }
munch! { [] x => 1 + 1; + y => 2; ( z ) }

macro_rules! callback { ($m:ident $($x:tt)*) => { $m! { $($x)* } }; }
callback! { trees a b }


macro_rules! define_plain {
    ($name:ident $x:ident) => {
        macro_rules! $name {
            ($y:ident) => { sink! { $y $x } };
            ($y:ident $z:expr) => { trees! { $z $x $y } };
        }
        $name! { inside }
    };
}
define_plain! { made outer }
made! { a }
made! { a 1 + 1 }

macro_rules! define_with_dollar {
    ($d:tt $name:ident) => {
        macro_rules! $name {
            ($d($d x:ident),*) => { sink! { $d($d x)* } };
        }
    };
}
define_with_dollar! { $ made_list }
made_list! { a, b }

macro_rules! crates {
    () => { trees! { $crate::a crate::a } };
    (define $name:ident) => {
        macro_rules! $name {
            () => { trees! { $crate::b } };
            ($crate) => { sink! { dollar crate } };
            (crate) => { sink! { plain crate } };
            (give) => { $name! { $crate } };
            ($i:ident) => { sink! { ident } };
        }
    };
    (path) => { crates! { read $crate::c } };
    (read $p:path) => { trees! { $p } };
    (tree) => { crates! { ident $crate } };
    (ident $i:ident) => { sink! { [$i] } };
}
crates! {}
crates! { define made_crate }
made_crate! {}
made_crate! { crate }
made_crate! { give }
made_crate! { other }
crates! { path }
crates! { tree }

// Fragments of all kinds beside each other, read a second time.
macro_rules! again {
    (@ $t:ty $b:block $s:stmt; $e:expr, $c:block $i:item $p:path $d:block $v:vis $f:ty) => {
        trees! { $t $b $s; $e, $c $i $p $d $v $f }
    };
    ($t:ty $b:block $s:stmt; $e:expr, $c:block $i:item $p:path $d:block $v:vis $f:ty) => {
        again! { @ $t $b $s; $e, $c $i $p $d $v $f }
    };
}
again! { Vec<Vec<u8>> { a } let b = c; d + e, { f } fn g() {} h::i { j } pub k }
again! { &'a l {} m(); n, { let o = p; } struct Q; r {} s }

// Expressions as the parts of a pattern.
macro_rules! ranges {
    ($a:expr, $b:expr) => { patterns! { $a..=$b, $a | $b, $a.., $a } };
}
ranges! { 1, 2 }
ranges! { a::B, -1 }
macro_rules! literal_ranges {
    ($a:literal, $b:literal) => { patterns! { $a..=$b, $a | $b, $a.., $a } };
}
literal_ranges! { 1, 2 }

// A doc comment in a call is the attribute with a raw text.
macro_rules! doc_texts {
    (#[doc = r" One"] $($r:tt)*) => { sink! { raw one } };
    (#[doc = " Two"] $($r:tt)*) => { sink! { plain two } };
    (#[doc = r#" a "b" "#] $($r:tt)*) => { sink! { with quotes } };
    (#[doc = r##" a "# "##] $($r:tt)*) => { sink! { with hashes } };
    (#![doc = r" In"] $($r:tt)*) => { sink! { inner } };
    (#[doc = $t:literal] $($r:tt)*) => { sink! { other $t } };
}
doc_texts! { /// One
}
doc_texts! { #[doc = r" One"] }
doc_texts! { #[doc = " One"] }
doc_texts! { /// Two
}
doc_texts! { #[doc = " Two"] }
doc_texts! { /** a "b" */ }
doc_texts! { /** a "# */ }
doc_texts! { //! In
}

// What stands behind a fragment does not belong to it.
macro_rules! meta_then { ($m:meta $($r:tt)*) => { trees! { $m then $($r)* } }; }
meta_then! { a => b }
meta_then! { a::b => c }
meta_then! { a(b) => c }
meta_then! { a = "b" => c }
meta_then! { unsafe(a) => b }
meta_then! { a == b }
meta_then! { a, b }
meta_then! { a + b }

macro_rules! stmt_then { ($s:stmt => $($r:tt)*) => { trees! { $s then $($r)* } }; }
stmt_then! { let a => b }
stmt_then! { let a: u8 => b }
stmt_then! { let a = 1 => b }
stmt_then! { a => b }
stmt_then! { a = b => c }
stmt_then! { m!(a) => b }
stmt_then! { struct S; => b }
stmt_then! { return => b }

macro_rules! expr_then { ($e:expr => $($r:tt)*) => { trees! { $e then $($r)* } }; }
expr_then! { a => b }
expr_then! { a = 1 => b }
expr_then! { a == 1 => b }
expr_then! { |x| x => b }
expr_then! { return => b }
expr_then! { break => b }
expr_then! { a as u8 => b }
expr_then! { a.. => b }
expr_then! { a..=b => c }
expr_then! { a < b => c }

macro_rules! ty_then {
    ($t:ty => $($r:tt)*) => { trees! { $t arrow $($r)* } };
    ($t:ty = $($r:tt)*) => { trees! { $t equals $($r)* } };
    ($t:ty | $($r:tt)*) => { trees! { $t or $($r)* } };
    ($t:ty : $($r:tt)*) => { trees! { $t colon $($r)* } };
    ($t:ty as $($r:tt)*) => { trees! { $t as $($r)* } };
    ($t:ty [$($r:tt)*]) => { trees! { $t square $($r)* } };
    ($t:ty { $($r:tt)* }) => { trees! { $t curly $($r)* } };
}
ty_then! { u8 => b }
ty_then! { dyn A => b }
ty_then! { fn(A) -> B => c }
ty_then! { Fn(A) -> B => c }
ty_then! { impl A + 'b => c }
ty_then! { A<B> => c }
ty_then! { A = b }
ty_then! { A<B> = c }
ty_then! { A | b }
ty_then! { A: b }
ty_then! { &'a A as b }
ty_then! { A [b] }
ty_then! { A { b } }

macro_rules! path_then {
    ($p:path => $($r:tt)*) => { trees! { $p arrow $($r)* } };
    ($p:path = $($r:tt)*) => { trees! { $p equals $($r)* } };
    ($p:path : $($r:tt)*) => { trees! { $p colon $($r)* } };
    ($p:path { $($r:tt)* }) => { trees! { $p curly $($r)* } };
}
path_then! { a::b => c }
path_then! { a<b> => c }
path_then! { a = b }
path_then! { a: b }
path_then! { a::b { c } }

macro_rules! pat_then {
    ($p:pat => $($r:tt)*) => { trees! { $p arrow $($r)* } };
    ($p:pat = $($r:tt)*) => { trees! { $p equals $($r)* } };
    ($p:pat if $($r:tt)*) => { trees! { $p if $($r)* } };
    ($p:pat in $($r:tt)*) => { trees! { $p in $($r)* } };
}
pat_then! { a => b }
pat_then! { 1.. => b }
pat_then! { a | b => c }
pat_then! { a = b }
pat_then! { a if b }
pat_then! { a in b }
