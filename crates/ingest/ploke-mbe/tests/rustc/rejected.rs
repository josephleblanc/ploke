//! Calls and rules that rustc refuses. `rejected.txt` holds its errors, one line for each, and `../expansions.rs`
//! compares the places. `make.sh` has saved them.
#![crate_type = "lib"]
#![allow(unused)]

macro_rules! sink { ($($t:tt)*) => {}; }

// ---- No rule matches ----

macro_rules! words {
    (a b c) => { sink! {} };
    (a $x:ident d e) => { sink! {} };
    ($($x:ident),+) => { sink! {} };
}
words! { a b x }
words! { a b d }
words! { a, }
words! {}
words! { a b d e f }
words! { (a) }

macro_rules! round { ((a)) => { sink! {} }; }
round! { [a] }
round! { (a b) }
round! { () }

macro_rules! nothing { () => { sink! {} }; }
nothing! { a }

macro_rules! some_vis { ($v:vis) => { sink! {} }; }
some_vis! {}

macro_rules! list { ($($x:ident),*) => { sink! {} }; }
list! { a, b, }
list! { a b }

macro_rules! old_expr { ($e:expr_2021) => { sink! {} }; }
old_expr! { _ }

macro_rules! arrow { ($a:tt => $b:tt) => { sink! {} }; }
arrow! { a = > b }

// ---- A fragment that does not parse ends the call, though a later rule would match ----

macro_rules! commits {
    (expr $x:expr) => { sink! {} };
    (ty $x:ty) => { sink! {} };
    (literal $x:literal) => { sink! {} };
    (block $x:block) => { sink! {} };
    (item $x:item) => { sink! {} };
    (stmt $x:stmt) => { sink! {} };
    (pat $x:pat) => { sink! {} };
    (path $x:path) => { sink! {} };
    (meta $x:meta) => { sink! {} };
    ($($x:tt)*) => { sink! {} };
}
commits! { expr a + }
commits! { expr #[a] }
commits! { ty Vec< }
commits! { literal -x }
commits! { block { a b } }
commits! { item a }
commits! { stmt let = 1 }
commits! { pat 1 | }
commits! { path a:: }
commits! { meta a = }
commits! { expr f(a b) }

// What follows a fragment is not a part of it, and here no rule goes on.
macro_rules! only { ($x:expr) => { sink! {} }; }
only! { a b }
only! { a; }
only! { a, b }

// ---- Two ways to go on ----

macro_rules! either { ($($x:ident)* $y:ident) => { sink! {} }; }
either! { a b }

macro_rules! either_literal { ($($x:literal)* $($y:tt)*) => { sink! {} }; }
either_literal! { a }
either_literal! { 1 }

macro_rules! token_or_fragment { ($(a)* $y:ident) => { sink! {} }; }
token_or_fragment! { b }
token_or_fragment! { a a }

// ---- The output cannot be made ----

macro_rules! lengths { ($($a:ident)*; $($b:ident)*) => { sink! { $($a $b)* } }; }
lengths! { a b; c }

macro_rules! still_repeats { ($($a:ident)*) => { sink! { $a } }; }
still_repeats! { a }

macro_rules! too_deep { ($($($a:ident)*;)*) => { sink! { $($a)* } }; }
too_deep! { a; }

macro_rules! no_names { ($a:ident) => { sink! { $($a)* } }; }
no_names! { a }

macro_rules! no_names_at_all { () => { sink! { $(a)* } }; }
no_names_at_all! {}

macro_rules! at_least_one { ($($a:ident)*) => { sink! { $($a)+ } }; }
at_least_one! { a }
at_least_one! {}

// ---- Rules that cannot be read ----

macro_rules! no_kind { ($x) => { sink! {} }; }
no_kind! { a }
macro_rules! bad_kind { ($x:thing) => { sink! {} }; }
macro_rules! bound_twice { ($x:ident $x:ident) => { sink! {} }; }
macro_rules! empty_repeat { ($()*) => { sink! {} }; }
macro_rules! empty_vis_repeat { ($($v:vis)*) => { sink! {} }; }
macro_rules! optional_separator { ($(a),?) => { sink! {} }; }
macro_rules! no_count { ($(a)) => { sink! {} }; }
macro_rules! no_arrow { () { sink! {} }; }
macro_rules! no_semicolon { () => { sink! {} } (a) => { sink! {} } }
macro_rules! no_output { () => sink; }
macro_rules! no_rules {}

// ---- What must not follow a fragment ----

macro_rules! expr_then_plus { ($x:expr + $y:expr) => { sink! {} }; }
macro_rules! expr_then_group { ($x:expr (a)) => { sink! {} }; }
macro_rules! expr_then_expr { ($($x:expr)*) => { sink! {} }; }
macro_rules! expr_separator { ($($x:expr)=>* ; $($y:expr)-*) => { sink! {} }; }
macro_rules! expr_in_group { (($x:expr) + [$y:expr]) => { sink! {} }; }
macro_rules! stmt_then_ident { ($x:stmt a) => { sink! {} }; }
macro_rules! pat_then_or { ($x:pat | $y:pat) => { sink! {} }; }
macro_rules! pat_param_then_or { ($x:pat_param | $y:pat_param) => { sink! {} }; }
macro_rules! pat_then_if { ($x:pat if $y:expr) => { sink! {} }; }
macro_rules! ty_then_plus { ($x:ty + a) => { sink! {} }; }
macro_rules! path_then_round { ($x:path (a)) => { sink! {} }; }
macro_rules! path_then_block { ($x:path $y:block $z:ident $w:tt a) => { sink! {} }; }
macro_rules! vis_then_plus { ($x:vis +) => { sink! {} }; }
macro_rules! vis_then_priv { ($x:vis priv) => { sink! {} }; }
macro_rules! vis_then_many { ($a:vis fn $b:vis (c) $d:vis $e:ident $f:vis $g:ty, $h:vis, &) => { sink! {} }; }
macro_rules! through_optional { ($x:expr $(,)? a) => { sink! {} }; }
macro_rules! through_repeat { ($($x:ty)* ; $($y:ty $(a)*)* b) => { sink! {} }; }
macro_rules! last_in_repeat { ($(a $x:expr)* +) => { sink! {} }; }
macro_rules! ty_then_many { ($a:ty {} $b:ty [] $c:ty => $d:ty , $e:ty > $f:ty = $g:ty : $h:ty as $i:ty where) => {}; }
macro_rules! inside_group { ([$x:expr a]) => { sink! {} }; }

// ---- One at most ----

macro_rules! optional { ($($x:ident)?) => { sink! {} }; }
optional! { a b }
