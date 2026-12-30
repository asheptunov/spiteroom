//! `rpe-mcp` lets an AI agent use the open Spiteroom over MCP. With a catalog's
//! path it serves that catalog instead, whether or not an app has it open.

use std::process::ExitCode;

use rpe_agent::session::{Session, Source};

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let source = match (args.next(), args.next()) {
        (None, _) => rpe_catalog::open_apps::folder().map(Source::OpenApp),
        (Some(catalog), None) => Some(Source::Fixed(catalog.into())),
        _ => None,
    };
    let Some(source) = source else {
        eprintln!("Usage: rpe-mcp [catalog.rpedb]");
        return ExitCode::from(2);
    };
    // Standard output carries the protocol, so messages for people go to standard error.
    let served = rpe_agent::mcp::serve(
        &mut Session::new(source),
        std::io::stdin().lock(),
        std::io::stdout().lock(),
    );
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rpe-mcp: {e:#}");
            ExitCode::FAILURE
        }
    }
}
