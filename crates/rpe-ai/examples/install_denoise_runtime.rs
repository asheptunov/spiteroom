//! Headless verification of the same optional runtime installation used by the GUI.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    {
        let dir = std::env::args_os()
            .nth(1)
            .ok_or("models directory required")?;
        rpe_ai::rtx_store::download(
            std::path::Path::new(&dir),
            |done, total| eprintln!("runtime_download={done}/{total}"),
            || false,
        )
        .map_err(std::io::Error::other)?;
    }
    #[cfg(not(windows))]
    return Err("NVIDIA runtime installation is Windows-only".into());
    #[cfg(windows)]
    Ok(())
}
