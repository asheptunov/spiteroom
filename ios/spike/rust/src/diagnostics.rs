use log::{Level, LevelFilter, Log, Metadata, Record};

struct ConsoleLogger;

impl Log for ConsoleLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= Level::Warn
            || (metadata.level() <= Level::Debug
                && (metadata.target().starts_with("eframe")
                    || metadata.target().starts_with("winit")
                    || metadata.target().starts_with("egui_wgpu")))
    }

    fn log(&self, record: &Record<'_>) {
        if self.enabled(record.metadata()) {
            crate::log(&format!(
                "[ios-prototype] {} {}: {}",
                record.level(),
                record.target(),
                record.args()
            ));
        }
    }

    fn flush(&self) {}
}

// The standalone executable owns the diagnostics for this process.
pub fn install() {
    let _ = log::set_logger(&ConsoleLogger);
    log::set_max_level(LevelFilter::Debug);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        crate::log(&format!("[ios-prototype] Rust panic: {info}"));
        previous(info);
    }));
}
