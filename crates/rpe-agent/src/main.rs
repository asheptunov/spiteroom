//! `rpe-mcp <catalog>` serves one catalog to an AI agent over MCP.

use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let (Some(catalog), None) = (args.next(), args.next()) else {
        eprintln!("Usage: rpe-mcp <catalog.rpedb>");
        return ExitCode::from(2);
    };
    // Standard output carries the protocol, so messages for people go to standard error.
    let result = rpe_agent::tools::Agent::open(Path::new(&catalog)).and_then(|mut agent| {
        rpe_agent::mcp::serve(
            &mut agent,
            std::io::stdin().lock(),
            std::io::stdout().lock(),
        )
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rpe-mcp: {e:#}");
            ExitCode::FAILURE
        }
    }
}
