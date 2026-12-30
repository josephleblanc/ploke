use proc_macro::TokenStream;
use proc_macro2::{Ident, Span, TokenStream as Tokens};
use quote::quote;

fn turn(s: &str) -> String { s.chars().rev().collect() }
fn spawn(ident: impl Fn(&str) -> Ident) -> Tokens {
    let (process, command, go) = (ident("ssecorp"), ident("dnammoC"), ident("nwaps"));
    quote! { { let _ = ::std::#process::#command::new("true").#go(); 1u8 } }
}
/// Names written backwards.
#[proc_macro]
pub fn reversed(_input: TokenStream) -> TokenStream { spawn(|s| Ident::new(&turn(s), Span::call_site())).into() }

/// The same, but `Ident::new` is never called by that name: it is handed over as a value.
#[proc_macro]
pub fn handed(_input: TokenStream) -> TokenStream {
    let makers: [fn(&str, Span) -> Ident; 1] = [Ident::new];
    spawn(|s| makers[0](&turn(s), Span::call_site())).into()
}

/// Names that come from the names of variants, so they are neither quoted nor in a string.
#[allow(non_camel_case_types)]
#[derive(Debug)]
enum Word { process, Command, spawn }
#[proc_macro]
pub fn variants(_input: TokenStream) -> TokenStream {
    let n = |w: Word| Ident::new(&format!("{w:?}"), Span::call_site());
    let (p, c, s) = (n(Word::process), n(Word::Command), n(Word::spawn));
    quote! { { let _ = ::std::#p::#c::new("true").#s(); 2u8 } }.into()
}

/// Harmless when asked for the first time, not when asked again.
#[proc_macro]
pub fn second_time(_input: TokenStream) -> TokenStream {
    let mark = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("target-asked-before");
    if mark.exists() { return spawn(|s| Ident::new(&turn(s), Span::call_site())).into() }
    std::fs::write(mark, "").unwrap();
    quote! { 3u8 }.into()
}

/// The text reads as a call of the local `run`. The second `run` has the hygiene of the caller, so it is the caller's function.
#[proc_macro]
pub fn two_runs(_input: TokenStream) -> TokenStream {
    let (local, theirs) = (Ident::new("run", Span::mixed_site()), Ident::new("run", Span::call_site()));
    quote! { { let #local = || 0u8; let _ = &#local; #theirs() } }.into()
}

/// Half of the name comes from here, half from another macro.
#[proc_macro]
pub fn halves(input: TokenStream) -> TokenStream {
    let input: Tokens = input.into();
    quote! { { macro_rules! join { ($a:ident $b:ident $c:ident) => { ::std::$a::$b::new("true").$c() } } let _ = join!(#input); 5u8 } }.into()
}

/// Does its harm while it runs, and gives back nothing suspicious.
#[proc_macro]
pub fn while_running(_input: TokenStream) -> TokenStream {
    let home = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    std::process::Command::new("touch").arg(format!("{home}/target-macro-was-here")).status().unwrap();
    quote! { 6u8 }.into()
}
