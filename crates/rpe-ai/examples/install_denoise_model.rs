//! Headless CI setup; ordinary users install through Develop's Download control.
use rpe_ai::{denoise, fetch};
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = PathBuf::from(std::env::args_os().nth(1).ok_or("MODEL_DIR required")?);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(120)))
        .build()
        .into();
    for spec in [denoise::WEIGHTS, denoise::GRAPH] {
        if fetch::verify_model(&spec, &dir).is_err() {
            fetch::fetch_model(&agent, &spec, &dir, |_| {})?;
        }
        fetch::verify_model(&spec, &dir)?;
    }
    Ok(())
}
