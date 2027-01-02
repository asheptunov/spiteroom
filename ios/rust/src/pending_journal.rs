//! A device-local checkpoint of a single unsaved Develop intent. No catalog
//! connection or native media grant is needed by the serial checkpoint writer.
use rpe_catalog::{Asset, Catalog, DevelopAction, DevelopHistoryId};
use rpe_core::DevelopSettings;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex, OnceLock},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    device: u64,
    inode: u64,
    asset: i64,
    hash: String,
    frame: u32,
    version: i64,
    ordinal: i64,
}

impl Identity {
    pub fn new(catalog: &Catalog, asset: &Asset) -> Option<Self> {
        let file = fs::metadata(catalog.path()?).ok()?;
        Some(Self {
            device: file.dev(),
            inode: file.ino(),
            asset: asset.id,
            hash: asset.content_hash.clone(),
            frame: asset.frame_index,
            version: asset.versions.active_version_id,
            ordinal: asset.versions.active_ordinal,
        })
    }
    pub fn matches_path(&self, path: &Path) -> bool {
        fs::metadata(path).is_ok_and(|file| file.dev() == self.device && file.ino() == self.inode)
    }
    pub fn matches_file(&self, catalog: &Catalog) -> bool {
        catalog.path().is_some_and(|path| self.matches_path(path))
    }
    pub fn matches_photo(&self, asset: &Asset) -> bool {
        self.asset == asset.id && self.hash == asset.content_hash && self.frame == asset.frame_index
    }
    pub fn asset(&self) -> i64 {
        self.asset
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Auto,
    Crop,
    RotateLeft,
    RotateRight,
    Mirror,
    Mask,
    Reset,
    Undo,
    Redo,
    RestoreHistory(i64),
    ExternalUpdate,
}
impl Action {
    pub fn matches_key(self, key: &str) -> bool {
        match self {
            Self::Auto => !matches!(key, "undo" | "redo" | "restore_history"),
            Self::Crop => key == "crop",
            Self::RotateLeft => key == "rotate_left",
            Self::RotateRight => key == "rotate_right",
            Self::Mirror => key == "mirror",
            Self::Mask => key == "mask",
            Self::Reset => key == "reset",
            Self::Undo => key == "undo",
            Self::Redo => key == "redo",
            Self::RestoreHistory(_) => key == "restore_history",
            Self::ExternalUpdate => key == "external_update",
        }
    }
}

impl From<DevelopAction> for Action {
    fn from(action: DevelopAction) -> Self {
        match action {
            DevelopAction::Auto => Self::Auto,
            DevelopAction::Crop => Self::Crop,
            DevelopAction::RotateLeft => Self::RotateLeft,
            DevelopAction::RotateRight => Self::RotateRight,
            DevelopAction::Mirror => Self::Mirror,
            DevelopAction::Mask => Self::Mask,
            DevelopAction::Reset => Self::Reset,
            DevelopAction::Undo => Self::Undo,
            DevelopAction::Redo => Self::Redo,
            DevelopAction::RestoreHistory(id) => Self::RestoreHistory(id),
            DevelopAction::ExternalUpdate => Self::ExternalUpdate,
        }
    }
}
impl From<Action> for DevelopAction {
    fn from(action: Action) -> Self {
        match action {
            Action::Auto => Self::Auto,
            Action::Crop => Self::Crop,
            Action::RotateLeft => Self::RotateLeft,
            Action::RotateRight => Self::RotateRight,
            Action::Mirror => Self::Mirror,
            Action::Mask => Self::Mask,
            Action::Reset => Self::Reset,
            Action::Undo => Self::Undo,
            Action::Redo => Self::Redo,
            Action::RestoreHistory(id) => Self::RestoreHistory(id),
            Action::ExternalUpdate => Self::ExternalUpdate,
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub format: u8,
    pub identity: Identity,
    pub latest: Option<DevelopHistoryId>,
    pub base: DevelopSettings,
    pub target: DevelopSettings,
    pub action: Action,
}

pub fn path(catalog_path: &Path) -> PathBuf {
    catalog_path.with_file_name("pending-develop.json")
}

pub fn read(path: &Path) -> Result<Option<Candidate>, String> {
    match fs::read(path) {
        Ok(bytes) => {
            let candidate: Candidate = serde_json::from_slice(&bytes)
                .map_err(|_| "The recovered edit could not be read.")?;
            if candidate.format != 1 {
                return Err("This recovery file uses an unsupported format.".into());
            }
            Ok(Some(candidate))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Could not read the recovered edit: {error}")),
    }
}

pub type ReadResult = Result<Option<Candidate>, String>;
pub fn read_async(path: PathBuf) -> mpsc::Receiver<ReadResult> {
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = send.send(read(&path));
    });
    receive
}

fn write(path: &Path, candidate: Option<&Candidate>) -> io::Result<()> {
    write_with_parent_sync(path, candidate, |parent| fs::File::open(parent)?.sync_all())
}

fn write_with_parent_sync(
    path: &Path,
    candidate: Option<&Candidate>,
    sync_parent: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    if let Some(candidate) = candidate {
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut temporary, candidate).map_err(io::Error::other)?;
        temporary.as_file().sync_all()?;
        temporary.persist(path)?;
    } else if let Err(error) = fs::remove_file(path) {
        if error.kind() != io::ErrorKind::NotFound {
            return Err(error);
        }
    }
    // A prior unlink may have succeeded before directory fsync failed. Even
    // when a retry sees NotFound, make that removal durable before reporting success.
    sync_parent(parent)
}

#[derive(Default)]
struct Mailbox {
    current: Option<(PathBuf, Arc<Candidate>)>,
    enqueued: Option<(PathBuf, Arc<Candidate>)>,
    result: Option<ResultSlot>,
    clearing: Option<PathBuf>,
    cleanup_optional: bool,
}
thread_local! { static MAILBOX: RefCell<Mailbox> = RefCell::new(Mailbox::default()); }
type ResultSlot = Arc<Mutex<Option<Result<(), String>>>>;
type Job = (PathBuf, Option<Arc<Candidate>>, ResultSlot, usize);
static WRITER: OnceLock<mpsc::Sender<Job>> = OnceLock::new();

fn writer() -> &'static mpsc::Sender<Job> {
    WRITER.get_or_init(|| {
        let (send, jobs) = mpsc::channel::<Job>();
        std::thread::spawn(move || {
            for (path, candidate, result, background) in jobs {
                *result.lock().unwrap() =
                    Some(write(&path, candidate.as_deref()).map_err(|error| error.to_string()));
                end_background(background);
            }
        });
        send
    })
}

fn send(path: PathBuf, candidate: Option<Arc<Candidate>>, background: usize) -> ResultSlot {
    let result = Arc::new(Mutex::new(None));
    if writer()
        .send((path, candidate, Arc::clone(&result), background))
        .is_err()
    {
        *result.lock().unwrap() = Some(Err("Recovery storage unavailable.".into()));
        end_background(background);
    }
    result
}

/// Reuse the immutable mailbox when an input frame did not change its intent.
pub fn already_published(
    path: &Path,
    identity: &Identity,
    latest: Option<DevelopHistoryId>,
    base: &DevelopSettings,
    target: &DevelopSettings,
    action: Action,
) -> bool {
    MAILBOX.with_borrow(|mailbox| {
        mailbox
            .current
            .as_ref()
            .is_some_and(|(existing_path, existing)| {
                existing_path == path
                    && &existing.identity == identity
                    && existing.latest == latest
                    && existing.action == action
                    && &existing.base == base
                    && &existing.target == target
            })
    })
}

/// Frames publish an immutable candidate; no disk work occurs during dragging.
/// A checkpoint is cleared only through the same ordered writer, after a save
/// or explicit discard. A newer checkpoint cannot be revived by an older job.
pub fn publish(candidate: Option<(PathBuf, Candidate)>, failed: bool) {
    MAILBOX.with_borrow_mut(|mailbox| {
        if candidate.is_some() {
            mailbox.cleanup_optional = false;
        }
        mailbox.current = candidate.map(|(path, candidate)| (path, Arc::new(candidate)));
        if mailbox.current.is_none() {
            if let Some((path, _)) = mailbox.enqueued.take() {
                mailbox.clearing = Some(path.clone());
                mailbox.result = Some(send(path, None, 0));
            }
        } else if failed && mailbox.current != mailbox.enqueued {
            enqueue(mailbox, 0);
        }
    });
}

/// A committed catalog change makes an old checkpoint safe to leave in place
/// if its removal fails. Discarding an unsaved edit requires durable cleanup.
pub fn mark_saved() {
    MAILBOX.with_borrow_mut(|mailbox| {
        mailbox.cleanup_optional = true;
    });
}
pub fn mark_discarded() {
    MAILBOX.with_borrow_mut(|mailbox| {
        mailbox.cleanup_optional = false;
    });
}
pub fn start_clear(path: PathBuf, saved: bool) {
    MAILBOX.with_borrow_mut(|mailbox| {
        mailbox.current = None;
        mailbox.enqueued = None;
        mailbox.cleanup_optional = saved;
        mailbox.clearing = Some(path.clone());
        mailbox.result = Some(send(path, None, 0));
    });
}
pub fn can_continue_cleanup() -> bool {
    MAILBOX.with_borrow(|mailbox| {
        mailbox.cleanup_optional && mailbox.clearing.is_some() && error_from(mailbox).is_some()
    })
}
pub fn continue_cleanup() {
    if can_continue_cleanup() {
        MAILBOX.with_borrow_mut(|mailbox| {
            mailbox.clearing = None;
            mailbox.result = None;
        });
    }
}

pub fn ensure_checkpoint() {
    MAILBOX.with_borrow_mut(|mailbox| {
        if mailbox.current.is_some() && mailbox.current != mailbox.enqueued {
            enqueue(mailbox, 0);
        }
    });
}

fn enqueue(mailbox: &mut Mailbox, background: usize) {
    if let Some((path, candidate)) = mailbox.current.clone() {
        mailbox.result = Some(send(path.clone(), Some(candidate.clone()), background));
        mailbox.enqueued = Some((path, candidate));
    } else {
        end_background(background);
    }
}

/// Called by UIKit before the renderer stops; requires no idle frame or app borrow.
pub fn checkpoint() {
    MAILBOX.with_borrow_mut(|mailbox| {
        if mailbox.current.is_some()
            && (mailbox.current != mailbox.enqueued
                || !mailbox
                    .result
                    .as_ref()
                    .is_some_and(|result| matches!(*result.lock().unwrap(), Some(Ok(())))))
        {
            enqueue(mailbox, begin_background());
        } else if let Some(path) = &mailbox.clearing {
            if !mailbox
                .result
                .as_ref()
                .is_some_and(|result| matches!(*result.lock().unwrap(), Some(Ok(()))))
            {
                mailbox.result = Some(send(path.clone(), None, begin_background()));
            }
        }
    });
}

fn error_from(mailbox: &Mailbox) -> Option<String> {
    mailbox.result.as_ref().and_then(|result| {
        result
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|value| value.as_ref().err().cloned())
    })
}
pub fn error() -> Option<String> {
    MAILBOX.with_borrow(error_from)
}

/// Keep the editor blocked until a discarded checkpoint is durably removed.
pub fn clearing() -> bool {
    MAILBOX.with_borrow_mut(|mailbox| {
        if mailbox.clearing.is_some()
            && mailbox
                .result
                .as_ref()
                .is_some_and(|result| matches!(*result.lock().unwrap(), Some(Ok(()))))
        {
            mailbox.clearing = None;
        }
        mailbox.clearing.is_some()
    })
}
pub fn retry_clear() {
    MAILBOX.with_borrow_mut(|mailbox| {
        if let Some(path) = &mailbox.clearing {
            mailbox.result = Some(send(path.clone(), None, 0));
        }
    });
}

/// Recovery starts with an existing checkpoint and must clear it on confirmation.
pub fn adopt(path: PathBuf, candidate: &Candidate) {
    MAILBOX.with_borrow_mut(|mailbox| {
        mailbox.enqueued = Some((path, Arc::new(candidate.clone())));
    });
}

#[cfg(test)]
pub fn discard_file(path: &Path) -> Result<(), String> {
    write(path, None).map_err(|error| error.to_string())
}

#[cfg(target_os = "ios")]
fn begin_background() -> usize {
    extern "C" {
        fn spiteroom_begin_edit_checkpoint() -> usize;
    }
    unsafe { spiteroom_begin_edit_checkpoint() }
}
#[cfg(not(target_os = "ios"))]
fn begin_background() -> usize {
    0
}
#[cfg(target_os = "ios")]
fn end_background(id: usize) {
    if id != 0 {
        extern "C" {
            fn spiteroom_end_edit_checkpoint(id: usize);
        }
        unsafe { spiteroom_end_edit_checkpoint(id) }
    }
}
#[cfg(not(target_os = "ios"))]
fn end_background(_: usize) {}

#[cfg(test)]
pub fn await_write() {
    let result = MAILBOX
        .with_borrow(|mailbox| mailbox.result.clone())
        .expect("checkpoint scheduled");
    for _ in 0..500 {
        if result.lock().unwrap().is_some() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("checkpoint timed out");
}

#[cfg(test)]
#[test]
fn discard_retry_syncs_parent_after_previous_unlink() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("pending-develop.json");
    fs::write(&path, b"checkpoint").unwrap();
    let failure = write_with_parent_sync(&path, None, |_| {
        Err(io::Error::other("simulated directory sync failure"))
    });
    assert!(failure.is_err());
    assert!(!path.exists());
    let mut synced = false;
    write_with_parent_sync(&path, None, |parent| {
        assert_eq!(parent, directory.path());
        synced = true;
        fs::File::open(parent)?.sync_all()
    })
    .unwrap();
    assert!(
        synced,
        "a retry must sync the directory even after the file is absent"
    );
}
