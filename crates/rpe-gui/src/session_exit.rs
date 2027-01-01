//! A local marker for whether the last tracked GUI session returned normally.
//! An interrupted session has no reliable exit reason and is never submitted
//! as a crash or attached to a report.

use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
};

pub(crate) const NOTICE: &str = "The previous session did not close normally.";

pub(crate) struct SessionExit {
    lock: File,
    marker: PathBuf,
}

impl SessionExit {
    /// Best effort: a concurrent instance owns the lock, so leave its state
    /// alone. Keep the same file across launches so the lock stays meaningful.
    pub(crate) fn start(path: &Path) -> io::Result<(Self, bool)> {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))?;
        lock.try_lock().map_err(io::Error::from)?;
        let interrupted = match OpenOptions::new().write(true).create_new(true).open(path) {
            Ok(_) => false,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let metadata = fs::symlink_metadata(path)?;
                if !metadata.is_file() || metadata.len() != 0 {
                    return Err(error);
                }
                true
            }
            Err(error) => return Err(error),
        };
        Ok((
            Self {
                lock,
                marker: path.to_owned(),
            },
            interrupted,
        ))
    }

    /// Called only when the GUI event loop returns, never on unwind.
    pub(crate) fn finish(self) -> io::Result<()> {
        fs::remove_file(&self.marker)
    }
}

impl Drop for SessionExit {
    fn drop(&mut self) {
        let _ = self.lock.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_return_clears_the_marker() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("active");
        let (first, interrupted) = SessionExit::start(&marker).unwrap();
        assert!(!interrupted);
        first.finish().unwrap();
        let (second, interrupted) = SessionExit::start(&marker).unwrap();
        assert!(!interrupted);
        second.finish().unwrap();
    }

    #[test]
    fn only_an_unfinished_session_is_reported_after_its_lock_is_released() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("active");
        let (first, interrupted) = SessionExit::start(&marker).unwrap();
        assert!(!interrupted);
        assert!(SessionExit::start(&marker).is_err());
        drop(first);

        let (second, interrupted) = SessionExit::start(&marker).unwrap();
        assert!(interrupted);
        second.finish().unwrap();
        let (_, interrupted) = SessionExit::start(&marker).unwrap();
        assert!(!interrupted);
    }

    #[test]
    fn unexpected_marker_contents_are_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("active");
        fs::write(&marker, b"unrelated").unwrap();
        assert!(SessionExit::start(&marker).is_err());
        assert_eq!(fs::read(&marker).unwrap(), b"unrelated");
    }

    #[test]
    fn killed_child_leaves_an_interrupted_session_marker() {
        use std::{
            io::{BufRead, BufReader},
            process::{Command, Stdio},
        };

        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("active");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "session_exit::tests::marker_child",
                "--nocapture",
            ])
            .env("SPITEROOM_TEST_SESSION_MARKER", &marker)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let (ready_send, ready_receive) = std::sync::mpsc::sync_channel(1);
        let reader = std::thread::spawn(move || {
            let ready = stdout
                .lines()
                .any(|line| line.unwrap().ends_with("marker ready"));
            let _ = ready_send.send(ready);
        });
        let ready = ready_receive.recv_timeout(std::time::Duration::from_secs(15)) == Ok(true);
        let alive = child.try_wait().unwrap().is_none();
        if alive {
            child.kill().unwrap();
        }
        assert!(!child.wait().unwrap().success());
        drop(stdin);
        reader.join().unwrap();
        assert!(ready && alive);
        assert!(marker.is_file());

        let (session, interrupted) = SessionExit::start(&marker).unwrap();
        assert!(interrupted);
        session.finish().unwrap();
    }

    #[test]
    fn marker_child() {
        let Some(marker) = std::env::var_os("SPITEROOM_TEST_SESSION_MARKER") else {
            return;
        };
        let (session, interrupted) = SessionExit::start(Path::new(&marker)).unwrap();
        assert!(!interrupted);
        println!("marker ready");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        session.finish().unwrap();
    }
}
