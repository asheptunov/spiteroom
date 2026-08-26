#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! Launcher for the `rpe-gui` binary. Everything real lives in the library
//! (`lib.rs`) so it can be imported by tests; this file only starts it.
//!
//! See `docs/architecture-budgets.md` P3.

fn main() -> eframe::Result<()> {
    rpe_gui::run()
}
