//! File logging for installed GUI launches.

use std::{
    backtrace::Backtrace,
    fs::{self, OpenOptions},
    io::Write,
    panic,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};

use chrono::Utc;
use rpe_intake::{
    current_architecture, current_platform, write_panic_capture, AppInfo, PanicCapture,
};

static LOG_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn init(log_dir: PathBuf) {
    let _ = fs::create_dir_all(&log_dir);
    let _ = LOG_DIR.set(log_dir);
    install_panic_hook();
    log_line(format!("{} starting", crate::branding::APP_NAME));
}

pub fn log_line(message: impl AsRef<str>) {
    let Some(dir) = LOG_DIR.get() else {
        return;
    };
    let _ = fs::create_dir_all(dir);
    append_line(&dir.join("app.log"), message.as_ref());
}

fn install_panic_hook() {
    #[cfg(debug_assertions)]
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let message = panic_message(info);
        let location = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_else(|| "unknown location".into());
        let backtrace = Backtrace::force_capture().to_string();

        if let Some(dir) = LOG_DIR.get() {
            let _ = fs::create_dir_all(dir);
            let capture = PanicCapture::new(
                Utc::now(),
                AppInfo {
                    version: env!("CARGO_PKG_VERSION").to_owned(),
                    build_sha: env!("RPE_GIT_SHA").to_owned(),
                },
                current_platform(),
                current_architecture(),
                &message,
                &location,
                &backtrace,
            );
            if let Ok(crash) = write_panic_capture(dir, &capture) {
                append_line(
                    &dir.join("app.log"),
                    &format!("panic log written to {}", crash.display()),
                );
            }
        }

        #[cfg(debug_assertions)]
        previous(info);
    }));
}

fn panic_message(info: &panic::PanicHookInfo<'_>) -> String {
    if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).into()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".into()
    }
}

fn append_line(path: &Path, message: &str) {
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} {message}", timestamp());
    }
}

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_is_available() {
        assert!(timestamp() > 0);
    }
}
