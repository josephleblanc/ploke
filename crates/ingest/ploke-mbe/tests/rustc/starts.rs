//! With which tokens each kind of fragment can start. Every line gives one token, or a fragment that another macro
//! has read, to a macro for each kind. If the fragment cannot start there, the second rule matches. If it can, the
//! first rule matches or the call is an error. `starts.txt` says which, by the numbers of the lines.
#![feature(macro_guard_matcher)]
#![crate_type = "lib"]

macro_rules! as_block { ($x:block) => {}; ($($t:tt)*) => { const _: () = (); }; }
macro_rules! as_expr { ($x:expr) => {}; ($($t:tt)*) => { const _: () = (); }; }
macro_rules! as_expr_2021 { ($x:expr_2021) => {}; ($($t:tt)*) => { const _: () = (); }; }
macro_rules! as_guard { ($x:guard) => {}; ($($t:tt)*) => { const _: () = (); }; }
macro_rules! as_ident { ($x:ident) => {}; ($($t:tt)*) => { const _: () = (); }; }
macro_rules! as_item { ($x:item) => {}; ($($t:tt)*) => { const _: () = (); }; }
macro_rules! as_lifetime { ($x:lifetime) => {}; ($($t:tt)*) => { const _: () = (); }; }
macro_rules! as_literal { ($x:literal) => {}; ($($t:tt)*) => { const _: () = (); }; }
macro_rules! as_meta { ($x:meta) => {}; ($($t:tt)*) => { const _: () = (); }; }
macro_rules! as_pat { ($x:pat) => {}; ($($t:tt)*) => { const _: () = (); }; }
macro_rules! as_pat_param { ($x:pat_param) => {}; ($($t:tt)*) => { const _: () = (); }; }
macro_rules! as_path { ($x:path) => {}; ($($t:tt)*) => { const _: () = (); }; }
macro_rules! as_stmt { ($x:stmt) => {}; ($($t:tt)*) => { const _: () = (); }; }
macro_rules! as_tt { ($x:tt) => {}; ($($t:tt)*) => { const _: () = (); }; }
macro_rules! as_ty { ($x:ty) => {}; ($($t:tt)*) => { const _: () = (); }; }
macro_rules! as_vis { ($x:vis) => {}; ($($t:tt)*) => { const _: () = (); }; }

macro_rules! starts {
    ($($t:tt)*) => {
        as_block! { $($t)* }
        as_expr! { $($t)* }
        as_expr_2021! { $($t)* }
        as_guard! { $($t)* }
        as_ident! { $($t)* }
        as_item! { $($t)* }
        as_lifetime! { $($t)* }
        as_literal! { $($t)* }
        as_meta! { $($t)* }
        as_pat! { $($t)* }
        as_pat_param! { $($t)* }
        as_path! { $($t)* }
        as_stmt! { $($t)* }
        as_tt! { $($t)* }
        as_ty! { $($t)* }
        as_vis! { $($t)* }
    };
}

macro_rules! give_block { ($x:block) => { starts! { $x } }; }
macro_rules! give_expr { ($x:expr) => { starts! { $x } }; }
macro_rules! give_expr_2021 { ($x:expr_2021) => { starts! { $x } }; }
macro_rules! give_guard { ($x:guard) => { starts! { $x } }; }
macro_rules! give_ident { ($x:ident) => { starts! { $x } }; }
macro_rules! give_item { ($x:item) => { starts! { $x } }; }
macro_rules! give_lifetime { ($x:lifetime) => { starts! { $x } }; }
macro_rules! give_literal { ($x:literal) => { starts! { $x } }; }
macro_rules! give_meta { ($x:meta) => { starts! { $x } }; }
macro_rules! give_pat { ($x:pat) => { starts! { $x } }; }
macro_rules! give_pat_param { ($x:pat_param) => { starts! { $x } }; }
macro_rules! give_path { ($x:path) => { starts! { $x } }; }
macro_rules! give_stmt { ($x:stmt) => { starts! { $x } }; }
macro_rules! give_tt { ($x:tt) => { starts! { $x } }; }
macro_rules! give_ty { ($x:ty) => { starts! { $x } }; }
macro_rules! give_vis { ($x:vis,) => { starts! { $x } }; }

starts! {}
starts! { a }
starts! { r#a }
starts! { r#true }
starts! { _ }
starts! { abstract }
starts! { as }
starts! { async }
starts! { await }
starts! { become }
starts! { box }
starts! { break }
starts! { const }
starts! { continue }
starts! { crate }
starts! { do }
starts! { dyn }
starts! { else }
starts! { enum }
starts! { extern }
starts! { false }
starts! { final }
starts! { fn }
starts! { for }
starts! { gen }
starts! { if }
starts! { impl }
starts! { in }
starts! { let }
starts! { loop }
starts! { macro }
starts! { match }
starts! { mod }
starts! { move }
starts! { mut }
starts! { override }
starts! { priv }
starts! { pub }
starts! { ref }
starts! { return }
starts! { self }
starts! { Self }
starts! { static }
starts! { struct }
starts! { super }
starts! { trait }
starts! { true }
starts! { try }
starts! { type }
starts! { typeof }
starts! { unsafe }
starts! { unsized }
starts! { use }
starts! { virtual }
starts! { where }
starts! { while }
starts! { yield }
starts! { auto }
starts! { default }
starts! { macro_rules }
starts! { raw }
starts! { safe }
starts! { union }
starts! { 'a }
starts! { 1 }
starts! { 1.0 }
starts! { "a" }
starts! { 'a' }
starts! { b"a" }
starts! { () }
starts! { [] }
starts! { {} }
starts! { ! }
starts! { - }
starts! { * }
starts! { | }
starts! { || }
starts! { & }
starts! { && }
starts! { .. }
starts! { ... }
starts! { ..= }
starts! { < }
starts! { << }
starts! { <- }
starts! { :: }
starts! { # }
starts! { ? }
starts! { , }
starts! { ; }
starts! { : }
starts! { = }
starts! { == }
starts! { != }
starts! { => }
starts! { -> }
starts! { + }
starts! { += }
starts! { -= }
starts! { @ }
starts! { $ }
starts! { . }
starts! { > }
starts! { >> }
starts! { % }
starts! { ^ }
starts! { / }
starts! { ~ }
give_block! { {} }
give_expr! { a }
give_expr! { a + b }
give_expr! { 1 }
give_expr! { -1 }
give_expr! { - a }
give_expr! { true }
give_expr_2021! { (1) }
give_guard! { if a }
give_ident! { a }
give_item! { struct A; }
give_lifetime! { 'a }
give_literal! { 1 }
give_literal! { -1 }
give_literal! { true }
give_meta! { a }
give_pat! { a }
give_pat_param! { 1 }
give_path! { a }
give_path! { a::b }
give_stmt! { a }
give_tt! { a }
give_ty! { a }
give_ty! { u8 }
give_vis! { pub, }
give_vis! { , }
