//! `reach-rustc`: which functions can reach what `xtask/reach/forbidden.txt` names, with rustc as the engine. See `README.md`.
//!
//! One program in three roles: started by a person it drives Cargo; Cargo starts it in place of `rustc`; and it starts itself once more to
//! judge the finished program.
#![feature(rustc_private)]

extern crate rustc_attr_ir;
extern crate rustc_data_structures;
extern crate rustc_driver;
extern crate rustc_hir;
extern crate rustc_interface;
extern crate rustc_middle;
extern crate rustc_mir_transform;
extern crate rustc_session;
extern crate rustc_span;
extern crate rustc_trait_selection;

mod collect;
mod compiler;
mod given;
mod judge;
mod launch;
mod lists;
mod programs;
mod record;

use std::process::ExitCode;

fn main() -> ExitCode {
    match std::env::var(compiler::ROLE).as_deref() {
        Ok("compile") => compiler::compile(),
        Ok("judge") => compiler::judge(),
        _ => match launch::run(std::env::args().skip(1).collect()) {
            Ok(code) => code,
            Err(error) => {
                eprintln!("error: {error}");
                ExitCode::from(2)
            }
        },
    }
}
