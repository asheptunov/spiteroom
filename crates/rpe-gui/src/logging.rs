//! File logging for installed GUI launches.

use std::{
    backtrace::Backtrace,
    fs::{self, OpenOptions},
    io::Write,
    panic,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use chrono::{Local, Utc};
use rpe_intake::{
    current_architecture, current_platform, write_panic_capture, AppInfo, PanicCapture,
};

/// Start a new log at launch once the old one is this big.
const LOG_CAP: u64 = 5 * 1024 * 1024;

static LOG_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn init(log_dir: PathBuf) {
    let _ = fs::create_dir_all(&log_dir);
    set_aside(&log_file(&log_dir), LOG_CAP);
    let _ = LOG_DIR.set(log_dir);
    install_panic_hook();
    log_line(format!(
        "{} starting: version {} ({}) on {} {}",
        crate::branding::APP_NAME,
        env!("CARGO_PKG_VERSION"),
        env!("RPE_GIT_SHA"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    ));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    fn name(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

pub fn log_line(message: impl AsRef<str>) {
    log(Level::Info, message);
}

/// The log of this and earlier runs.
pub fn log_file(log_dir: &Path) -> PathBuf {
    log_dir.join("app.log")
}

pub fn log(level: Level, message: impl AsRef<str>) {
    let Some(dir) = LOG_DIR.get() else {
        return;
    };
    let _ = fs::create_dir_all(dir);
    append_line(&log_file(dir), level, message.as_ref());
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
        // Not a crash to report: `graphics::loss` closes and reopens the window.
        if crate::graphics::loss::lost() && std::thread::current().name() == Some("main") {
            log(
                Level::Error,
                format!("drawing stopped at {location}: {message}"),
            );
            return;
        }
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
                    &log_file(dir),
                    Level::Error,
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

/// One write per line, so that lines from several threads never mix.
fn append_line(path: &Path, level: Level, message: &str) {
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let time = Local::now().format("%Y-%m-%d %H:%M:%S%.3f %:z");
        let message = message.trim_end().replace('\n', "\n    ");
        let line = format!("{time} {:5} {message}\n", level.name());
        let _ = f.write_all(line.as_bytes());
    }
}

/// Keep one earlier log beside the new one.
fn set_aside(log: &Path, cap: u64) {
    if fs::metadata(log).is_ok_and(|m| m.len() > cap) {
        let _ = fs::rename(log, log.with_file_name("app.previous.log"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_have_a_time_and_a_level_and_never_mix() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_file(dir.path());
        std::thread::scope(|s| {
            for n in 0..8 {
                let log = &log;
                s.spawn(move || {
                    for _ in 0..50 {
                        append_line(log, Level::Warn, &format!("thread {n} ends"));
                    }
                });
            }
        });
        let text = fs::read_to_string(&log).unwrap();
        assert_eq!(text.lines().count(), 400);
        for line in text.lines() {
            let (time, rest) = line.split_once(" WARN  thread ").expect(line);
            assert!(chrono::DateTime::parse_from_str(time, "%Y-%m-%d %H:%M:%S%.3f %:z").is_ok());
            assert!(rest.len() == 6 && rest.ends_with(" ends"), "{line}");
        }
    }

    #[test]
    fn a_big_log_is_set_aside_once() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_file(dir.path());
        append_line(&log, Level::Info, "old\nand more");
        set_aside(&log, 1000);
        assert!(log.exists());
        set_aside(&log, 10);
        assert!(!log.exists());
        let old = fs::read_to_string(dir.path().join("app.previous.log")).unwrap();
        assert!(old.contains("INFO  old\n    and more"), "{old}");
    }
}
