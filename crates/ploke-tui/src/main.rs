#![allow(unused_variables, unused_imports, dead_code)]

// TODO:
//
// 1 Add serialization support for saving/loading conversations
// 2 Implement scrolling through long message histories
// 3 Add visual indicators for branch points
// 4 Implement sibling navigation (up/down between children of same parent)
// 5 Add color coding for different message types (user vs assistant)

use std::process::ExitCode;

use ploke_tui::{tracing_setup, try_main};
use syn_parser::parser::std_source::{StdMaker, make_if_asked};

fn main() -> color_eyre::Result<ExitCode> {
    // This process can be one that ploke has started for a single task.
    if let Some(code) = make_if_asked() {
        return Ok(code);
    }
    run()?;
    Ok(ExitCode::SUCCESS)
}

#[tokio::main]
async fn run() -> color_eyre::Result<()> {
    let _guard = tracing_setup::init_tracing();
    //  TODO: Getting weird stuff writing to terminal, might be this.
    //  Look more into it later
    // color_eyre::config::HookBuilder::default()
    //     .display_location_section(true)
    //     .install()?;

    if let Err(e) = try_main(StdMaker::of_this_program()?).await {
        tracing::error!(error = %e, "Application error");
        return Err(e);
    }
    tracing::info!("Application exited normally");
    Ok(())
}
