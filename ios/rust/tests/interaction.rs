//! Exercise the actual iPad input and viewport modules without launching UIKit.
//! The native entry point and console bridge are the only host substitutions.
#![allow(dead_code)]

#[path = "../src/app.rs"]
mod app;
#[path = "../src/card_copy.rs"]
mod card_copy;
#[path = "../src/catalog_session.rs"]
mod catalog_session;
#[path = "../src/file_registry.rs"]
mod file_registry;
#[path = "../src/gestures.rs"]
mod gestures;
#[path = "../src/lifecycle.rs"]
mod lifecycle;
#[path = "../src/pending_journal.rs"]
mod pending_journal;
#[path = "../src/render.rs"]
mod render;
#[path = "../src/render_denoise.rs"]
mod render_denoise;

fn log(message: &str) {
    eprintln!("{message}");
}
