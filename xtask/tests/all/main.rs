//! All integration tests of this crate in one program: each program is linked with all that the crate uses.

mod clean_target;
mod cli_invariant_tests;
mod command_acceptance_db;
mod command_acceptance_parse;
mod context_tests;
mod parse_debug_commands;
mod read_packages;
mod record_macros;
