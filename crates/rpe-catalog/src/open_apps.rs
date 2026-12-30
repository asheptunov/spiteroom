//! Which copies of the app are open, and what each one shows.
//!
//! An agent's server starts long before or after the app does, so neither can
//! tell the other where the catalog is. Each open app keeps a small file in one
//! folder for the whole user account, and holds a lock beside it for as long as
//! it runs. A file whose lock is free was left by an app that has stopped.

use serde::{Deserialize, Serialize};
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenApp {
    pub catalog: PathBuf,
    /// The user lets agents work with this app.
    pub agents: bool,
    /// When the user last switched to its window, in milliseconds since 1970.
    pub used: u64,
}

pub fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_millis() as u64)
}

/// The folder every app and server of this user shares. It is in the home folder
/// because packaged programs on Windows see their own copy of `AppData`.
pub fn folder() -> Option<PathBuf> {
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = std::env::var_os(home).filter(|h| !h.is_empty())?;
    Some(
        PathBuf::from(home)
            .join(rpe_core::brand::HOME_DOTDIR)
            .join("open"),
    )
}

/// One running app's entry. Dropping it takes the entry away.
#[derive(Debug)]
pub struct Entry {
    file: PathBuf,
    said: Option<OpenApp>,
    lock: Option<File>,
}

fn lock_of(file: &Path) -> PathBuf {
    file.with_extension("lock")
}

impl Entry {
    pub fn new(folder: &Path) -> io::Result<Entry> {
        std::fs::create_dir_all(folder)?;
        let file = folder.join(format!("{}-{}.json", std::process::id(), now()));
        let lock = File::create(lock_of(&file))?;
        lock.lock()?;
        Ok(Entry {
            file,
            said: None,
            lock: Some(lock),
        })
    }

    /// Say what the app has open now. Writes only when that has changed.
    pub fn say(&mut self, app: OpenApp) -> io::Result<()> {
        if self.said.as_ref() == Some(&app) {
            return Ok(());
        }
        let draft = self.file.with_extension("tmp");
        std::fs::write(&draft, serde_json::to_vec(&app)?)?;
        std::fs::rename(draft, &self.file)?;
        self.said = Some(app);
        Ok(())
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
        self.lock = None;
        let _ = std::fs::remove_file(lock_of(&self.file));
    }
}

/// Open apps, the one used last first.
pub fn list(folder: &Path) -> Vec<OpenApp> {
    let Ok(files) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut out: Vec<OpenApp> = Vec::new();
    for file in files.flatten().map(|f| f.path()) {
        if file.extension().is_none_or(|e| e != "json") {
            continue;
        }
        if !running(&file) {
            let _ = std::fs::remove_file(&file);
            let _ = std::fs::remove_file(lock_of(&file));
            continue;
        }
        let read = std::fs::read(&file).ok();
        out.extend(read.and_then(|b| serde_json::from_slice(&b).ok()));
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.used));
    out
}

fn running(file: &Path) -> bool {
    match File::open(lock_of(file)).map(|lock| lock.try_lock()) {
        Ok(Err(TryLockError::WouldBlock)) => true,
        Ok(_) => false,
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, used: u64) -> OpenApp {
        OpenApp {
            catalog: name.into(),
            agents: true,
            used,
        }
    }

    #[test]
    fn open_apps_are_listed_with_the_last_used_first() {
        let dir = tempfile::tempdir().unwrap();
        assert!(list(dir.path()).is_empty());
        let mut first = Entry::new(dir.path()).unwrap();
        first.say(app("first", 5)).unwrap();
        // The name holds the time, and this process has one number.
        std::thread::sleep(std::time::Duration::from_millis(5));
        let mut second = Entry::new(dir.path()).unwrap();
        second.say(app("second", 9)).unwrap();
        assert_eq!(list(dir.path()), [app("second", 9), app("first", 5)]);
        first.say(app("first", 12)).unwrap();
        assert_eq!(list(dir.path())[0], app("first", 12));
        drop(first);
        assert_eq!(list(dir.path()), [app("second", 9)]);
        drop(second);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn an_app_that_stopped_without_closing_is_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let left = serde_json::to_vec(&app("gone", 5)).unwrap();
        std::fs::write(dir.path().join("1-1.json"), &left).unwrap();
        std::fs::write(dir.path().join("1-1.lock"), "").unwrap();
        std::fs::write(dir.path().join("2-1.json"), &left).unwrap();
        assert!(list(dir.path()).is_empty());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn shared_folder_uses_brand_home_dotdir() {
        if let Some(path) = folder() {
            assert!(
                path.ends_with(Path::new(rpe_core::brand::HOME_DOTDIR).join("open")),
                "unexpected open_apps folder: {}",
                path.display()
            );
        }
    }
}
